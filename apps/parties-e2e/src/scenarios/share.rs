//! Sharing a screen and music: the menu, music from one member to the
//! other, the picker, the stream on both sides, the stream on the whole
//! screen and in a window of its own, the camera menu.
//!
//! The clients run with `--video none --audio none`: what they share is
//! a test pattern that moves, the music is a tone that stands for what
//! the machine plays, and what a member hears is read from virtual
//! speakers. No screen of the machine is captured, nothing it plays is
//! recorded, and nothing is played on it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::client::{Area, Client, NETWORK, Res, SOON};
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
use crate::tree::Layout;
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
pub(super) fn start_share(client: &Client) -> Res<()> {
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
pub(super) fn watch(viewer: &Client, owner: u64) -> Res<()> {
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
pub(super) struct Smoothness {
    /// Different pictures a second.
    pub pictures: f64,
    /// Looks a second: more pictures than this cannot be told.
    pub looks: f64,
}

/// Looks at a small part of the picture of a stream as often as a
/// screenshot can be taken, for about two seconds, and counts how often
/// it was another picture. The frames of a stream are not frames the
/// window presents by itself, so a recording does not see them.
pub(super) fn smoothness(client: &Client, element: &str) -> Res<Smoothness> {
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

/// The tone a driven client "plays" for a capture of what the machine
/// plays, on its left channel, in Hz (`system_sound`).
const MUSIC_HZ: f64 = 440.0;
/// How loud a tone must be in what the speakers were handed to count as
/// heard, and how quiet to count as not heard: the music is a tone of
/// 0.25, and a codec lies between.
const HEARD: f64 = 0.03;
const SILENT: f64 = 0.01;
/// How long the speakers are listened to for one measure.
const LISTEN: Duration = Duration::from_millis(900);

/// The id of the tile of the music `owner` shares, when the stage has
/// it: the tile that holds the control `control`.
fn music_tile(layout: &Layout, owner: u64, control: &str) -> Option<String> {
    [
        format!("stage-stream-{owner}"),
        format!("stage-stream-{owner}-music"),
    ]
    .into_iter()
    .find(|tile| layout.has(&format!("{tile}-{control}")))
}

/// The ids of the rows of the music menu.
fn music_sources(layout: &Layout) -> Vec<String> {
    layout
        .with_prefix("music-source-")
        .into_iter()
        .filter_map(|node| node.id.clone())
        .filter(|id| {
            id.strip_prefix("music-source-").is_some_and(|rest| {
                !rest.is_empty() && rest.chars().all(|character| character.is_ascii_digit())
            })
        })
        .collect()
}

/// Opens the music menu from the stream menu and waits for its list.
fn open_music_menu(client: &Client) -> Res<Layout> {
    if !truthy(client.state()?.at("music_menu")) {
        stream_menu(client)?;
        client.click("stream-music")?;
    }
    client.wait_layout("the sources of the music menu", NETWORK, |layout| {
        !music_sources(layout).is_empty()
    })
}

/// Chooses the first source of the music menu and presses "Share music".
fn press_share_music(client: &Client) -> Res<()> {
    let layout = open_music_menu(client)?;
    if let Some(source) = music_sources(&layout).first() {
        client.click(source)?;
    }
    client.click("music-start")?;
    Ok(())
}

/// Starts music on `a` and waits until both sides have its tile.
fn start_music(a: &Client, b: &Client, owner: u64) -> Res<(String, String)> {
    press_share_music(a)?;
    a.wait_state("the music to run", NETWORK, |state| {
        state.at("me.streams.music") == true
    })?;
    let own = a.wait_layout("the own tile of the music", NETWORK, |layout| {
        music_tile(layout, owner, "stop").is_some()
    })?;
    let other = b.wait_layout(
        "the tile of the music at the other member",
        NETWORK,
        |layout| music_tile(layout, owner, "volume").is_some(),
    )?;
    Ok((
        music_tile(&own, owner, "stop").unwrap_or_default(),
        music_tile(&other, owner, "volume").unwrap_or_default(),
    ))
}

/// Waits until the music of `owner` is gone on both sides.
fn music_gone(a: &Client, b: &Client, owner: u64) -> bool {
    let at_owner = a
        .wait_state("the music to end", NETWORK, |state| {
            state.at("me.streams.music") != true
        })
        .is_ok();
    let at_other = b
        .wait_layout("the tile of the music to go", NETWORK, |layout| {
            music_tile(layout, owner, "volume").is_none()
        })
        .is_ok();
    at_owner && at_other
}

/// The ids of the notices that show.
fn notice_ids(client: &Client) -> Res<Vec<u64>> {
    Ok(client
        .state()?
        .at("toasts")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|toast| toast["id"].as_u64())
        .collect())
}

/// The text of a notice with `words` that came since `before`.
fn notice_with(client: &Client, before: &[u64], words: &str) -> Option<String> {
    let came = |state: &crate::client::State| -> Option<String> {
        state
            .at("toasts")
            .as_array()?
            .iter()
            .filter(|toast| toast["id"].as_u64().is_some_and(|id| !before.contains(&id)))
            .filter_map(|toast| toast["text"].as_str())
            .find(|text| text.contains(words))
            .map(str::to_owned)
    };
    client
        .wait_state("a notice", NETWORK, |state| came(state).is_some())
        .ok()
        .and_then(|state| came(&state))
}

/// Music, end to end between two clients: the menu, a capture that
/// fails, the share, what the other member sees and hears, volume and
/// mute, and the three ways it ends.
fn music(world: &mut World, a: &Client, b: &Client, owner: u64) -> Res<()> {
    // The menu.
    stream_menu(a)?;
    if !a.layout()?.has("stream-music") {
        world
            .report
            .fail("the stream menu offers music", "there is no #stream-music");
        calm(a);
        return Ok(());
    }
    let opened = press::press(a, "stream-music", "music-menu-opens", &Area::Window)?;
    let layout = open_music_menu(a);
    world.report.add(
        "\"Music\" of the stream menu opens \"Share music\" with what plays sound",
        if truthy(opened.after.at("music_menu")) && layout.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        match &layout {
            Ok(layout) => format!(
                "\"{}\", {} source(s): {}; {}",
                layout.text_in("music-title"),
                music_sources(layout).len(),
                layout.text_in("music-list"),
                layout.text_in("music-room")
            ),
            Err(fault) => fault.to_string(),
        },
        None,
        &a.shot_or_none("music-menu"),
    );
    screen::expect_animated(world, "the music menu comes in animated", &opened.motion);
    if layout.is_err() {
        calm(a);
        return Ok(());
    }
    screen::audit_overlay(world, a, "the music menu")?;
    let cancelled = press::press(a, "music-cancel", "music-cancel", &Area::Window)?;
    world.report.check(
        "\"Cancel\" closes the music menu, and nothing is shared",
        !truthy(cancelled.after.at("music_menu")) && cancelled.after.at("me.streams.music") != true,
        cancelled.effect(),
    );
    screen::expect_animated(world, "the music menu goes out animated", &cancelled.motion);

    // A device that cannot capture what it plays says so.
    a.sound(&json!({ "action": "capture_fails", "on": true }))?;
    let before = notice_ids(a)?;
    press_share_music(a)?;
    let refused = notice_with(a, &before, "cannot capture");
    world.report.add(
        "music on a device that cannot capture what it plays is refused with a notice",
        if refused.is_some() && a.state()?.at("me.streams.music") != true {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!("the notice: {refused:?}"),
        None,
        &a.shot_or_none("music-refused"),
    );
    a.sound(&json!({ "action": "capture_fails", "on": false }))?;
    calm(a);
    // Whatever the refusal left behind is ended before the next start.
    let _ = a.wait_state("the refused music to be gone", SOON, |state| {
        state.at("me.streams.music") != true
    });

    // The share: a tile on both sides, and the other member hears it.
    let quiet = b.hears(MUSIC_HZ, Duration::from_millis(500))?;
    let (own, tile) = match start_music(a, b, owner) {
        Ok(tiles) => tiles,
        Err(fault) => {
            world.report.add(
                "music is shared into the room, and the other member gets its tile",
                Outcome::Fail,
                fault.to_string(),
                None,
                &[a.shot_or_none("music-own"), b.shot_or_none("music-other")].concat(),
            );
            calm(a);
            return Ok(());
        }
    };
    let b_layout = b.layout()?;
    world.report.add(
        "music is shared into the room, and the other member gets its tile",
        Outcome::Pass,
        format!(
            "the sharer's tile says \"{}\" with \"{}\"; the other member's says \"{}\" at {}",
            a.layout()?.text_in(&format!("{own}-caption")),
            a.layout()?.text_in(&format!("{own}-stop")),
            b_layout.text_in(&format!("{tile}-caption")),
            b_layout.text_in(&format!("{tile}-volume"))
        ),
        None,
        &[a.shot_or_none("music-own"), b.shot_or_none("music-other")].concat(),
    );
    screen::audit_layouts(
        world,
        b,
        &Screen {
            name: "voice room with a music tile",
            ..Screen::default()
        },
    )?;
    let full = b.hears(MUSIC_HZ, LISTEN)?;
    let capture = a.state()?.system["devices"]["capture"].clone();
    world.report.check(
        "the other member hears the music",
        full >= HEARD && quiet <= SILENT,
        format!(
            "the tone the sharer's device \"plays\" ({MUSIC_HZ} Hz) is in what the other member's virtual \
             speakers were handed at {full:.3}; before the share at {quiet:.3}; the capture: {capture}"
        ),
    );
    let own_side = a.hears(MUSIC_HZ, Duration::from_millis(500))?;
    world.report.check(
        "the sharer does not hear their own music back",
        own_side <= SILENT,
        format!("the tone is in the sharer's own speakers at {own_side:.3}"),
    );

    // Volume: the knob dragged from the middle of the slider, which is as
    // it was sent, to a quarter of it.
    let track = b.reach(&format!("{tile}-music-volume"))?.rect;
    let at = |part: f32| (track.x + track.w * part, track.y + track.h / 2.0);
    b.drag(at(0.5), at(0.25))?;
    let shown = b.layout()?.text_in(&format!("{tile}-volume"));
    let percent = |shown: &str| shown.trim_end_matches('%').parse().unwrap_or(0);
    let half = b.hears(MUSIC_HZ, LISTEN)?;
    // How loud half is, is the client's choice (it is no straight
    // line): quieter by a clear step and still there is what is asked.
    world.report.check(
        "the slider makes the music quieter for this member, and not silent",
        (40..=60).contains(&percent(&shown)) && half < full * 0.8 && half > SILENT,
        format!(
            "the tile says {shown}; the tone was at {full:.3} and is at {half:.3}, {:.0} % of it",
            half / full.max(1e-9) * 100.0
        ),
    );
    b.drag(at(0.25), at(0.5))?;
    let shown = b.layout()?.text_in(&format!("{tile}-volume"));
    world.report.check(
        "the slider brings the volume back",
        (90..=110).contains(&percent(&shown)),
        format!("the tile says {shown}"),
    );

    // Mute, for oneself.
    let muted = press::press(b, &format!("{tile}-mute"), "music-mute", &Area::Window)?;
    screen::discard(&muted.motion);
    let caption = b.layout()?.text_in(&format!("{tile}-caption"));
    let silent = b.hears(MUSIC_HZ, LISTEN)?;
    world.report.check(
        "muting the music silences it for this member, and the tile says so",
        silent <= SILENT && caption.contains("muted for you"),
        format!("the tile says \"{caption}\"; the tone is at {silent:.3}"),
    );
    b.click(&format!("{tile}-mute"))?;
    let back = b.hears(MUSIC_HZ, LISTEN)?;
    world.report.check(
        "unmuting brings the music back",
        back >= HEARD,
        format!("the tone is at {back:.3}"),
    );

    // It ends by "Stop" of the own tile.
    let stopped = press::press(a, &format!("{own}-stop"), "music-stop", &Area::Window)?;
    screen::discard(&stopped.motion);
    let gone = music_gone(a, b, owner);
    let after = b.hears(MUSIC_HZ, Duration::from_millis(500))?;
    world.report.check(
        "\"Stop\" on the own tile ends the music for everyone",
        gone && after <= SILENT,
        format!("the other member's tile is gone: {gone}; the tone is at {after:.3}"),
    );

    // It ends when what played it is closed, with a notice.
    if start_music(a, b, owner).is_ok() {
        let before = notice_ids(a)?;
        a.sound(&json!({ "action": "capture_ends" }))?;
        let notice = notice_with(a, &before, "Your music stopped");
        let gone = music_gone(a, b, owner);
        world.report.add(
            "music whose source ends stops, and the sharer is told",
            if gone && notice.is_some() {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!("the notice: {notice:?}"),
            None,
            &a.shot_or_none("music-source-ended"),
        );
    } else {
        world.report.fail(
            "music can be shared a second time",
            "the second share did not start",
        );
    }
    calm(a);

    // It ends by a second press on "Music" of the stream menu.
    if start_music(a, b, owner).is_ok() {
        stream_menu(a)?;
        a.click("stream-music")?;
        world.report.check(
            "a second press on \"Music\" of the stream menu ends the music",
            music_gone(a, b, owner) && !truthy(a.state()?.at("music_menu")),
            "",
        );
    } else {
        world.report.fail(
            "music can be shared a third time",
            "the third share did not start",
        );
    }
    calm(a);
    Ok(())
}

/// [`smoothness`] of the same element in two clients, at the same time.
fn both_smoothness(a: &Client, b: &Client, element: &str) -> Res<(Smoothness, Smoothness)> {
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| smoothness(a, element).map_err(|fault| fault.to_string()));
        let second = smoothness(b, element).map_err(|fault| fault.to_string());
        (first.join(), second)
    });
    let first = first.map_err(|_| "the look at the first client ended in a panic")??;
    Ok((first, second?))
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
    screen::expect_animated(world, "the stream menu comes in animated", &menu.motion);

    calm(&a);

    // Music.
    music(world, &a, &b, a_user)?;

    // The picker.
    stream_menu(&a)?;
    let picker = press::press(&a, "stream-screen", "share-picker-opens", &Area::Window)?;
    world.report.check(
        "\"Screen\" opens the picker of what to share",
        truthy(picker.after.at("share")),
        picker.effect(),
    );
    screen::expect_animated(world, "the share picker comes in animated", &picker.motion);
    // Only the tab of screens is pictured: the tab of windows may list
    // what else runs on this machine.
    let shot = a.shot_or_none("share-picker");
    screen::audit_overlay(world, &a, "the share picker")?;
    // The pictures of what can be shared come a moment after the list.
    let pictured = |layout: &Layout| -> (usize, usize) {
        let sources: Vec<String> = layout
            .with_prefix("share-source-")
            .into_iter()
            .filter_map(|node| node.id.clone())
            .filter(|id| {
                id.strip_prefix("share-source-").is_some_and(|rest| {
                    !rest.is_empty() && rest.chars().all(|character| character.is_ascii_digit())
                })
            })
            .collect();
        let with_picture = sources
            .iter()
            .filter(|id| layout.has(&format!("{id}-picture")))
            .count();
        (with_picture, sources.len())
    };
    let arrived = a.wait_layout("the pictures of the sources", NETWORK, |layout| {
        let (with_picture, sources) = pictured(layout);
        sources > 0 && with_picture == sources
    });
    let (with_picture, sources) = pictured(&a.layout()?);
    world.report.add(
        "every source of the share picker gets a picture",
        if arrived.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!("{with_picture} of {sources} sources have a picture"),
        None,
        &[shot, a.shot_or_none("share-picker-pictures")].concat(),
    );
    if a.layout()?.has("share-refresh") {
        let refreshed = press::press(&a, "share-refresh", "share-refresh", &Area::Window)?;
        screen::discard(&refreshed.motion);
        let again = a.wait_layout("the pictures after a refresh", NETWORK, |layout| {
            let (with_picture, sources) = pictured(layout);
            sources > 0 && with_picture == sources
        });
        let (with_picture, sources) = pictured(&a.layout()?);
        world.report.check(
            "\"Refresh\" lists the sources again, with their pictures",
            again.is_ok() && truthy(a.state()?.at("share")),
            format!("{with_picture} of {sources} sources have a picture after it"),
        );
    } else {
        world.report.fail(
            "the share picker has \"Refresh\"",
            "there is no #share-refresh",
        );
    }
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
        // Both sides are looked at at the same time, twice, and the
        // better look of each counts: what else the machine does then
        // slows both alike. A preview at a third of the rate, which is
        // the defect this is for, stays far below either way.
        let (mut mine, mut remote) = both_smoothness(&a, &b, &own)?;
        let (again_mine, again_remote) = both_smoothness(&a, &b, &own)?;
        if again_mine.pictures > mine.pictures {
            mine = again_mine;
        }
        if again_remote.pictures > remote.pictures {
            remote = again_remote;
        }
        world.report.add(
            "the own preview of a share is as smooth as what the others see",
            if mine.pictures >= remote.pictures * 0.7 && mine.pictures >= 8.0 {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!(
                "the own preview shows {:.1} different pictures a second (at {:.1} looks a second), the watching \
                 side {:.1} (at {:.1}), both looked at at once, the better of two looks; above the rate of the \
                 looks the two cannot be told apart",
                mine.pictures, mine.looks, remote.pictures, remote.looks
            ),
            None,
            &a.shot_or_none("stream-own-preview"),
        );
    }

    share_card(world, &a, a_user)?;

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
            // The next scenario opens the first two; the sound row is
            // inert without sound; "Back" leaves the stream, and has its
            // own step below.
            skip: &[
                "stream-pop-out",
                "stream-fullscreen",
                "stream-mute",
                "stream-volume",
                "stream-back",
            ],
            inert: &["stream-sound"],
            ..Screen::default()
        },
        &watching_stream,
    )?;
    // What stands at the right edge of the bar over the stream stays
    // there in the smallest window.
    watch(&b, a_user)?;
    screen::right_edge_holds(
        world,
        &b,
        "the buttons of the bar over a watched stream",
        &[("stream-fullscreen", "stream-bar")],
    )?;

    // Back to the room's stage without leaving the room: by Escape, and
    // by "Back" of the bar over the stream.
    for (way, how) in [("Escape", "Escape"), ("stream-back", "\"Back\" of its bar")] {
        watch(&b, a_user)?;
        if way == "Escape" {
            b.escape()?;
        } else if b.layout()?.has(way) {
            b.click(way)?;
        }
        let closed = b
            .wait_state("the stream view to close", SOON, |state| {
                !truthy(state.at("stream_view"))
            })
            .is_ok();
        let state = b.state()?;
        let stays =
            truthy(state.at("me.room")) && b.layout()?.has(&format!("stage-stream-{a_user}-watch"));
        world.report.add(
            &format!("{how} leaves a watched stream, and the room with the tile of the stream stays"),
            if closed && stays {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!(
                "the stream view closed: {closed}; the client is in the room: {}; the tile offers to watch \
                 again: {}",
                truthy(state.at("me.room")),
                b.layout()?.has(&format!("stage-stream-{a_user}-watch"))
            ),
            None,
            &if closed && stays {
                Vec::new()
            } else {
                b.shot_or_none("stream-view-stays")
            },
        );
    }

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
    whole_screen_controls(world, &b)?;
    b.escape()?;
    let normal = b
        .wait_state("the stream to leave the whole screen", SOON, |state| {
            state.at("stream_view.fullscreen") != true
        })
        .is_ok();
    // One layer for one key: the stream is still watched, in the window.
    let watched = truthy(b.state()?.at("stream_view"));
    world.report.check(
        "Escape leaves the whole screen, and the stream is still watched",
        normal && watched,
        format!("left the whole screen: {normal}; the stream view is open: {watched}"),
    );
    b.go_home()?;
    // A second Escape leaves the stream.
    if normal && watched {
        b.escape()?;
        let left = b
            .wait_state("the stream view to close", SOON, |state| {
                !truthy(state.at("stream_view"))
            })
            .is_ok();
        world.report.check(
            "a second Escape, after the whole screen was left, leaves the watched stream",
            left && truthy(b.state()?.at("me.room")),
            "",
        );
    }
    finish(&a, &b)
}

/// Whether the client hides the pointer of the mouse where the test has
/// it: a window hides it over itself alone, so the pointer of the machine
/// is left as it is.
fn pointer_hidden(client: &Client) -> Res<bool> {
    Ok(client.state()?.window["cursor"] == "None")
}

/// What lies on a stream that fills a screen: the bar and the cursor
/// parking slot. They leave when the pointer rests or parks, with the
/// pointer, and come back when it moves; each way with a fade.
fn whole_screen_controls(world: &World, b: &Client) -> Res<()> {
    let layout = b.layout()?;
    let (x, y) = (layout.width * 0.5, layout.height * 0.4);
    // The pointer moves: everything is there.
    b.hover_at(x, y)?;
    b.hover_at(x + 6.0, y + 6.0)?;
    let layout = b.wait_layout("the bar of the stream", SOON, |layout| {
        layout.has("stream-bar")
    });
    let Ok(layout) = layout else {
        world.report.fail(
            "a stream on the whole screen has its bar",
            "there is no #stream-bar after the pointer moved",
        );
        return Ok(());
    };
    let slot = layout.by_id("cursor-parking-slot").map(|slot| slot.rect);
    let words = layout.text_in("cursor-parking-mark");
    world.report.add(
        "a stream on the whole screen has a cursor parking slot in the middle of its bar, and says so",
        if slot.is_some_and(|slot| {
            (slot.center().0 - layout.width / 2.0).abs() <= 1.0
                && slot.y + slot.h >= layout.height - 1.0
        }) && words.split_whitespace().collect::<Vec<_>>() == ["Cursor", "parking", "slot"]
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the slot is at {}; it says \"{words}\"",
            slot.map_or_else(
                || "no place".to_owned(),
                |slot| format!("{:.0},{:.0}, {:.0}x{:.0}", slot.x, slot.y, slot.w, slot.h)
            )
        ),
        None,
        &b.shot_or_none("whole-screen-controls"),
    );
    world.report.check(
        "the pointer shows while it moves over a stream on the whole screen",
        !pointer_hidden(b)?,
        "",
    );
    let Some(slot) = slot else {
        return Ok(());
    };

    // Parked: the pointer and everything on the picture leave.
    let (slot_x, slot_y) = slot.center();
    b.hover_at(slot_x, slot_y)?;
    let leaving = screen::watch(b, "stream-bar", false, Duration::from_secs(2))?;
    let after = b.layout()?;
    world.report.add(
        "a pointer in the cursor parking slot hides the pointer and what lies on the picture",
        if pointer_hidden(b)?
            && !after.has("stream-bar")
            && !after.has("cursor-parking-mark")
            && after.has("cursor-parking-slot")
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the client asked to hide the pointer: {}; the bar is there: {}; the mark of the slot is there: {}",
            pointer_hidden(b)?,
            after.has("stream-bar"),
            after.has("cursor-parking-mark")
        ),
        None,
        &b.shot_or_none("pointer-parked"),
    );
    screen::expect_watched(
        world,
        "what lies on a stream on the whole screen fades out when the pointer parks",
        &leaving,
        false,
    );
    // A parked pointer that moves inside its slot brings nothing back.
    b.hover_at(slot_x + 3.0, slot_y - 3.0)?;
    std::thread::sleep(Duration::from_millis(300));
    world.report.check(
        "a pointer that moves inside the slot stays parked",
        pointer_hidden(b)? && !b.layout()?.has("stream-bar"),
        "",
    );

    // Out of the slot: both are back.
    b.hover_at(x, y)?;
    let coming = screen::watch(b, "stream-bar", true, Duration::from_secs(2))?;
    let after = b.layout()?;
    world.report.check(
        "leaving the slot brings the pointer and what lies on the picture back",
        !pointer_hidden(b)? && after.has("stream-bar") && after.has("cursor-parking-mark"),
        format!(
            "the client asks to hide the pointer: {}; the bar is there: {}",
            pointer_hidden(b)?,
            after.has("stream-bar")
        ),
    );
    screen::expect_watched(
        world,
        "what lies on a stream on the whole screen fades in when the pointer leaves the slot",
        &coming,
        true,
    );

    // A pointer that rests: the same after a moment.
    let resting = screen::watch(b, "stream-bar", false, Duration::from_secs(7))?;
    let rested = resting.last().map_or(0.0, |look| look.at_ms);
    world.report.check(
        "the bar of a stream on the whole screen leaves when the pointer rests, and the pointer with it",
        !b.layout()?.has("stream-bar") && pointer_hidden(b)?,
        format!(
            "after {rested:.0} ms the bar is there: {}; the client asks to hide the pointer: {}",
            b.layout()?.has("stream-bar"),
            pointer_hidden(b)?
        ),
    );
    screen::expect_watched(
        world,
        "the bar of a stream on the whole screen fades out",
        &resting,
        false,
    );
    b.hover_at(x - 8.0, y)?;
    let back = b
        .wait_layout("the bar to come back", SOON, |layout| {
            layout.has("stream-bar")
        })
        .is_ok();
    world.report.check(
        "a pointer that moves again brings the bar and the pointer back",
        back && !pointer_hidden(b)?,
        "",
    );
    Ok(())
}

/// The readings of the card "what I send" on the own tile of a share:
/// the rows that say what holds a share back.
fn share_card(world: &mut World, a: &Client, owner: u64) -> Res<()> {
    let button = format!("stage-stream-{owner}-diagnostics");
    if !a.layout()?.has(&button) {
        world.report.fail(
            "the own tile of a share opens the readings of what is sent",
            format!("there is no #{button}"),
        );
        return Ok(());
    }
    a.click(&button)?;
    let rows = [
        ("share-diagnostics-encoder-target", "asked"),
        ("share-diagnostics-encoder-encoder-rate", "encoder set to"),
        ("share-diagnostics-frames-source", "from the source"),
        ("share-diagnostics-frames-submitted", "to the encoder"),
    ];
    // The readings come with the first report of the encoder.
    let read = a.wait_layout("the readings of the share", NETWORK, |layout| {
        layout
            .text_in("share-diagnostics-frames-source")
            .contains(" of ")
    });
    let layout = a.layout()?;
    let card = layout.text_in("share-diagnostics-layer");
    let values: Vec<String> = rows
        .iter()
        .map(|(id, label)| format!("{label}: {}", layout.text_in(id)))
        .collect();
    world.report.add(
        "the readings of a share say what was asked, what the encoder is set to, and what the source and \
         the encoder got",
        if read.is_ok()
            && rows.iter().all(|(id, label)| {
                card.contains(label) && layout.text_in(id).chars().any(|c| c.is_ascii_digit())
            })
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        values.join("; "),
        None,
        &a.shot_or_none("share-readings"),
    );
    // "30 of 60 fps": a source that is slower than what was asked is what
    // holds the share back, and the card has to say so. The test pattern
    // of a driven client is such a source.
    let source = layout.text_in("share-diagnostics-frames-source");
    let numbers: Vec<f64> = source
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .filter_map(|part| part.parse().ok())
        .collect();
    if let [delivered, target] = numbers[..]
        && delivered < target * 0.8
    {
        let summary = layout.text_in("share-diagnostics-summary");
        let note = layout.text_in("share-diagnostics-note");
        world.report.check(
            "a share whose source is slower than what was asked says that the source holds it back",
            summary != "Nothing holds this share back" || !note.is_empty(),
            format!("from the source: {source}; the card says \"{summary}\" and notes \"{note}\""),
        );
    }
    screen::audit_layouts(
        world,
        a,
        &Screen {
            name: "voice room with the readings of a share",
            ..Screen::default()
        },
    )?;
    a.click_if_there("share-diagnostics-close")?;
    // The card leaves with a movement: it is in the window a moment
    // longer.
    world.report.check(
        "the readings of a share can be closed",
        a.wait_gone("share-diagnostics-layer").is_ok(),
        "",
    );
    Ok(())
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
        None,
        std::slice::from_ref(&opened.motion.sheet),
    );
    if truthy(opened.after.at("camera_menu")) {
        screen::expect_animated(world, "the camera menu comes in animated", &opened.motion);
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

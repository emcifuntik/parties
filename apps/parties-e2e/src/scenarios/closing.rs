//! A request to close the window, in each state that could swallow it:
//! a dialog, an open list, a running camera preview, a watched stream, a
//! stream in a window of its own, a share with music and a camera.
//!
//! The request is the one the close button, Alt+F4 and the taskbar make
//! (`request_close` of the toolkit). A client without a tray icon ends at
//! the first one, whatever it shows.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::client::{Client, NETWORK, Res, SOON};
use crate::press::truthy;
use crate::report::Outcome;
use crate::world::World;

use super::settings::open_page;
use super::share::{start_share, watch};
use super::voice::{join_room, user_of};
use super::{calm, members};

/// How long a client has to end after a request to close.
const ENDS_WITHIN: Duration = Duration::from_secs(6);

/// The ids of the windows the client has.
fn window_ids(client: &Client) -> Vec<String> {
    client
        .windows()
        .unwrap_or_default()
        .iter()
        .filter_map(|window| window["id"].as_str().map(str::to_owned))
        .collect()
}

/// Asks the window `window` of the client (its main one without a name)
/// to close.
fn request_close(client: &Client, window: Option<&str>) {
    let arguments = match window {
        Some(window) => json!({ "action": "request_close", "window": window }),
        None => json!({ "action": "request_close" }),
    };
    // A client that ends at once may not answer any more.
    let _ = client.call("lurq_interact", arguments);
}

/// One request to close the main window of a client that is in the
/// state `showing`; a second one when it still runs. Says which one
/// ended it, and takes the client out of the world.
fn close_while(world: &mut World, client: Arc<Client>, showing: &str) -> Res<()> {
    let name = client.name.clone();
    let shots = client.shot_or_none(&format!("before-close-{showing}"));
    let windows = window_ids(&client);
    request_close(&client, None);
    let first = client.with_proc(|proc| proc.wait_exit(ENDS_WITHIN));
    let (outcome, said) = match first {
        Some(status) if status.success() => {
            (Outcome::Pass, "it ended at the first request".to_owned())
        }
        Some(status) => (
            Outcome::Fail,
            format!("it ended at the first request, with {status}"),
        ),
        None => {
            let left = window_ids(&client);
            request_close(&client, None);
            let second = client.with_proc(|proc| proc.wait_exit(ENDS_WITHIN));
            (
                Outcome::Fail,
                format!(
                    "it still ran {} s after the first request, with the windows {left:?} (before it: \
                     {windows:?}); {}",
                    ENDS_WITHIN.as_secs(),
                    match second {
                        Some(status) => format!("a second request ended it, with {status}"),
                        None => "a second request did not end it either".to_owned(),
                    }
                ),
            )
        }
    };
    world.report.add(
        &format!("one request to close ends a client {showing}"),
        outcome,
        said,
        None,
        &shots,
    );
    drop(client);
    world.stop_client(&name);
    Ok(())
}

pub fn closing(world: &mut World) -> Res<()> {
    // A dialog.
    let (_, b) = members(world)?;
    open_page(&b, "keys")?;
    b.click("keys-add-passkey")?;
    b.wait_state("a dialog", SOON, |state| truthy(state.at("key_dialog")))?;
    close_while(world, b, "that shows a dialog")?;

    // An open list.
    let (_, b) = members(world)?;
    open_page(&b, "voice-and-audio")?;
    b.click("voice-input-device")?;
    b.wait_state("an open list", SOON, |state| truthy(state.at("open_list")))?;
    close_while(world, b, "that shows an open list")?;

    // The preview of the camera, and the test of the microphone.
    let (_, b) = members(world)?;
    open_page(&b, "voice-and-audio")?;
    b.click("voice-test-microphone")?;
    open_page(&b, "video-and-sharing")?;
    if b.state()?.at("video.camera_preview") != true {
        b.click("video-preview-toggle")?;
    }
    b.wait_layout("the picture of the camera", NETWORK, |layout| {
        layout.has("video-preview-live")
    })?;
    close_while(world, b, "whose camera preview and microphone test run")?;

    // A watched stream.
    let (a, b) = members(world)?;
    join_room(&a)?;
    let a_user = user_of(&a)?;
    start_share(&a)?;
    watch(&b, a_user)?;
    close_while(world, b, "that watches a stream")?;

    // A stream in a window of its own: a request to that window closes
    // the stream and nothing else; one to the main window ends the client.
    let (a, b) = members(world)?;
    start_share(&a)?;
    watch(&b, a_user)?;
    b.click("stream-pop-out")?;
    let out = b
        .wait_state("the stream to be popped out", SOON, |state| {
            state.at("stream_view.popped_out") == true
        })
        .is_ok();
    std::thread::sleep(Duration::from_millis(600));
    let other = window_ids(&b).into_iter().find(|id| id != "main");
    if let (true, Some(other)) = (out, other) {
        request_close(&b, Some(&other));
        let back = b
            .wait_state("the stream to come back", SOON, |state| {
                state.at("stream_view.popped_out") != true
            })
            .is_ok();
        std::thread::sleep(Duration::from_millis(400));
        world.report.check(
            "a request to close the window of a stream closes that window, and the client goes on",
            back && b.runs() && window_ids(&b) == ["main"],
            format!(
                "the client runs: {}; its windows: {:?}",
                b.runs(),
                window_ids(&b)
            ),
        );
        calm(&b);
        watch(&b, a_user)?;
        b.click("stream-pop-out")?;
        b.wait_state("the stream to be popped out again", SOON, |state| {
            state.at("stream_view.popped_out") == true
        })?;
        std::thread::sleep(Duration::from_millis(600));
        close_while(world, b, "that shows a stream in a window of its own")?;
    } else {
        world.report.fail(
            "a stream can be popped out before the client is closed",
            format!("the windows of the client: {:?}", window_ids(&b)),
        );
    }

    // The one who shares: a screen, music and a camera at once.
    let (a, b) = members(world)?;
    join_room(&b)?;
    start_share(&a)?;
    for (row, field, accept) in [
        ("stream-music", "me.streams.music", "music-start"),
        ("stream-camera", "me.streams.camera", "camera-start"),
    ] {
        if a.state()?.at(field) == true {
            continue;
        }
        calm(&a);
        a.click("stream-button")?;
        a.wait_id("stream-menu")?;
        a.click(row)?;
        a.wait_id(accept)?;
        // The list of what there is comes a moment after the menu.
        std::thread::sleep(Duration::from_millis(500));
        a.click(accept)?;
        let _ = a.wait_state("the share to run", NETWORK, |state| state.at(field) == true);
    }
    let shares = a.state()?.at("me.streams").clone();
    world.report.check(
        "a screen, music and a camera are shared at once",
        shares["screen"] == true && shares["music"] == true && shares["camera"] == true,
        format!("the client shares: {shares}"),
    );
    close_while(world, a, "that shares a screen, music and a camera")?;
    // The other member sees all of it end.
    let gone = b
        .wait_layout("the tiles of the one who left", NETWORK, |layout| {
            layout
                .with_prefix(&format!("stage-stream-{a_user}"))
                .is_empty()
        })
        .is_ok();
    world.report.add(
        "what a closed client shared is gone for the other member",
        if gone { Outcome::Pass } else { Outcome::Fail },
        "",
        None,
        &b.shot_or_none("after-the-sharer-closed"),
    );

    // Both are back for whatever is run next.
    let (a, b) = members(world)?;
    calm(&a);
    calm(&b);
    Ok(())
}

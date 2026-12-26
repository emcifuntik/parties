//! Settings: every page, and the key dialogs.

use std::time::Duration;

use serde_json::json;

use crate::client::{Area, Client, NETWORK, Res, SHORTLY, SOON};
use crate::motion::{Motion, Verdict};
use crate::png;
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
use crate::world::{NAME_A, World};

use super::{calm, identity, owner};

/// The pages of Settings, by the end of their id in the list.
const PAGES: [&str; 8] = [
    "profile",
    "keys",
    "voice-and-audio",
    "video-and-sharing",
    "hotkeys",
    "app-and-notifications",
    "appearance",
    "storage",
];

/// Opens a page of Settings.
pub(super) fn open_page(client: &Client, page: &str) -> Res<()> {
    calm(client);
    if client.state()?.at("switcher.view") != "Settings" {
        client.click("switch-settings")?;
    }
    client.wait_id("settings-nav")?;
    let row = format!("settings-{page}");
    if !client
        .layout()?
        .by_id(&row)
        .is_some_and(|row| row.has_class("current"))
    {
        client.click(&row)?;
    }
    client.wait_layout(&format!("the page {page} of Settings"), SOON, |layout| {
        layout
            .by_id(&row)
            .is_some_and(|row| row.has_class("current"))
            && layout.has("settings-page")
    })?;
    Ok(())
}

/// A slider is dragged: the value beside it follows, and goes back when
/// the knob is dragged back.
fn slider(world: &World, a: &Client, page: &str, id: &str, value: &str) -> Res<()> {
    open_page(a, page)?;
    if !a.layout()?.has(id) {
        world.report.fail(
            &format!("the page {page} has the slider #{id}"),
            "it is not there",
        );
        return Ok(());
    }
    let track = a.reach(id)?.rect;
    let at = |part: f32| (track.x + track.w * part, track.y + track.h / 2.0);
    let before = a.layout()?.text_in(value);
    // Wherever the knob is, a press on the track brings it under the
    // pointer; from there it is dragged.
    a.drag(at(0.5), at(0.2))?;
    let low = a.layout()?.text_in(value);
    a.drag(at(0.2), at(0.8))?;
    let high = a.layout()?.text_in(value);
    world.report.add(
        &format!("the slider #{id} follows a drag"),
        if low != high { Outcome::Pass } else { Outcome::Fail },
        format!("it said \"{before}\", then \"{low}\" at a fifth of its track and \"{high}\" at four fifths"),
        None,
        &a.shot_or_none(&format!("slider-{id}")),
    );
    Ok(())
}

/// "Reset to defaults", after the audit of the page took shortcuts away:
/// with every shortcut at its default the button rightly changes nothing.
fn hotkeys_page(world: &World, a: &Client) -> Res<()> {
    open_page(a, "hotkeys")?;
    if !a.layout()?.has("hotkeys-reset") {
        world.report.fail(
            "the hotkeys page has \"Reset to defaults\"",
            "there is no #hotkeys-reset",
        );
        return Ok(());
    }
    // A shortcut is taken from the keys that are pressed.
    let field = "hotkey-toggle-mute";
    if a.layout()?.has(field) {
        let pressed = press::press(a, field, "hotkey-capture", &Area::Window)?;
        screen::discard(&pressed.motion);
        if truthy(pressed.after.at("hotkeys.capturing")) {
            a.key("F9", &["ctrl", "shift"])?;
            a.settle();
            let keys = a.layout()?.text_in(&format!("{field}-keys"));
            world.report.add(
                "a shortcut is taken from the keys pressed into its field",
                if keys.contains("F9") && !truthy(a.state()?.at("hotkeys.capturing")) {
                    Outcome::Pass
                } else {
                    Outcome::Fail
                },
                format!("after Ctrl+Shift+F9 the field says \"{keys}\""),
                None,
                &a.shot_or_none("hotkey-captured"),
            );
            if truthy(a.state()?.at("hotkeys.capturing")) {
                a.click_if_there(field)?;
            }
        } else {
            world.report.skip(
                "a shortcut is taken from the keys pressed into its field",
                format!(
                    "a press on the field did not start a capture in a client without global shortcuts \
                     (--no-hotkeys); it said: {}",
                    pressed.after.at("toasts")
                ),
            );
        }
    }

    // One shortcut less than the defaults, whatever the audit left.
    let unset = a
        .layout()?
        .with_prefix("hotkey-")
        .into_iter()
        .filter_map(|node| node.id.clone())
        .find(|id| id.ends_with("-unset"));
    if let Some(unset) = unset {
        a.click(&unset)?;
        a.settle();
    }
    let reset = press::press(a, "hotkeys-reset", "hotkeys-reset", &Area::Window)?;
    world.report.add(
        "\"Reset to defaults\" brings the shortcuts back",
        if reset
            .changed
            .iter()
            .any(|field| field.starts_with("hotkeys"))
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        reset.effect(),
        None,
        std::slice::from_ref(&reset.motion.sheet),
    );
    Ok(())
}

pub fn settings(world: &mut World) -> Res<()> {
    // In a party, so that the pages that list parties have a row.
    let a = owner(world)?;
    let light = a
        .state()?
        .at("light")
        .as_str()
        .unwrap_or("Night")
        .to_lowercase();

    // The list of pages itself: every row leads to its page, animated.
    open_page(&a, PAGES[0])?;
    for page in &PAGES[1..3] {
        let pressed = press::press(
            &a,
            &format!("settings-{page}"),
            &format!("settings-to-{page}"),
            &Area::Window,
        )?;
        world.report.check(
            &format!("the row \"{page}\" of Settings opens its page"),
            pressed
                .layout
                .by_id(&format!("settings-{page}"))
                .is_some_and(|row| row.has_class("current")),
            pressed.effect(),
        );
        screen::expect_animated(
            world,
            &format!("the change to the page \"{page}\" is animated"),
            &pressed.motion,
        );
    }

    for page in PAGES {
        let enter = |client: &Client| -> Res<()> { open_page(client, page) };
        let name = format!("Settings / {page}");
        let outcome = screen::audit(
            world,
            &a,
            &Screen {
                name: &name,
                root: Some("settings-page"),
                // Pressed below, once there is something to reset.
                // and the tests of the audio and video pages, which
                // have steps of their own below: a preview or a test
                // left running would be in every recording after it.
                skip: &[
                    "hotkeys-reset",
                    "video-preview-toggle",
                    "voice-test-microphone",
                    "voice-test-output",
                ],
                // The volume is a row like the switches beside it that holds
                // a slider, dragged below. With the sound "Off" all are inert.
                inert: &["app-sound-*"],
                ..Screen::default()
            },
            &enter,
        );
        if let Err(fault) = outcome {
            world.report.add(
                &format!("{name} is audited to its end"),
                Outcome::Fail,
                format!("stopped: {fault}"),
                None,
                &a.shot_or_none(&format!("{name}-stopped")),
            );
            calm(&a);
        }
        match page {
            "profile" => profile_picture(world, &a)?,
            "voice-and-audio" => voice_page(world, &a)?,
            "video-and-sharing" => video_page(world, &a)?,
            "hotkeys" => hotkeys_page(world, &a)?,
            "app-and-notifications" => slider(
                world,
                &a,
                page,
                "app-sound-volume",
                "app-sound-volume-value",
            )?,
            "appearance" => {
                reduced_motion(world, &a)?;
                // Back to the light the run started with.
                open_page(&a, page)?;
                let _ = a.click_if_there(&format!("light-{light}"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The picture of the Profile page: with one, "Remove" stands before
/// "Change picture", which keeps its place at the edge of the card.
fn profile_picture(world: &World, a: &Client) -> Res<()> {
    let step = "a profile with a picture offers \"Remove\" before \"Change picture\"";
    open_page(a, "profile")?;
    if !a.layout()?.has("profile-change-picture") {
        world
            .report
            .fail(step, "there is no #profile-change-picture");
        return Ok(());
    }
    // The audit of the page may have removed the picture: choose one.
    if !a.layout()?.has("profile-remove-picture") {
        let file = world.scratch_file("profile.png", &png::picture(256))?;
        a.answer_dialog("open_picture", &[&file])?;
        a.click("profile-change-picture")?;
        if a.wait_id("crop-save").is_ok() {
            a.click("crop-save")?;
            a.wait_gone("crop-save")?;
        } else {
            calm(a);
        }
    }
    // "Remove" fades in: it is waited for.
    let layout = a.wait_layout("the picture of the profile", NETWORK, |layout| {
        layout.has("profile-remove-picture") && layout.has("profile-picture-file")
    });
    let before = layout.as_ref().is_ok_and(|layout| {
        match (
            layout.by_id("profile-remove-picture"),
            layout.by_id("profile-change-picture"),
        ) {
            (Some(remove), Some(change)) => remove.rect.right() <= change.rect.x + 1.0,
            _ => false,
        }
    });
    world.report.add(
        step,
        if before { Outcome::Pass } else { Outcome::Fail },
        match &layout {
            Ok(layout) => format!(
                "the card names the file \"{}\"",
                layout.text_in("profile-picture-file")
            ),
            Err(fault) => fault.to_string(),
        },
        None,
        &a.shot_or_none("profile-picture"),
    );
    Ok(())
}

/// One press on a second list while a first is open opens the second:
/// the press that closes the open list is not lost.
fn second_list(world: &World, a: &Client, first: &str, second: &str) -> Res<()> {
    let step = "one press on another list while a list is open opens that list";
    calm(a);
    a.click(first)?;
    let open = a.wait("the first list", SOON, |state, layout| {
        truthy(state.at("open_list")) && layout.has("list-option-0")
    });
    let Ok((state, layout)) = open else {
        world
            .report
            .fail(step, format!("#{first} did not open its list"));
        calm(a);
        return Ok(());
    };
    // Not where the open list lies: a press there is a press on a row.
    let covered = match (layout.by_id(second), layout.by_id("list-popup")) {
        (Some(field), Some(list)) => {
            let (x, y) = field.rect.center();
            list.rect.contains(x, y)
        }
        _ => false,
    };
    if covered || !layout.has(second) {
        world.report.skip(
            step,
            format!("the open list of #{first} lies over #{second}, or it is not there"),
        );
        calm(a);
        return Ok(());
    }
    let was = state.at("open_list").clone();
    let pressed = press::press(a, second, "second-list", &Area::Window)?;
    screen::discard(&pressed.motion);
    let opened = a
        .wait("the second list", SOON, |state, layout| {
            truthy(state.at("open_list"))
                && *state.at("open_list") != was
                && layout.has("list-option-0")
        })
        .is_ok();
    world.report.add(
        step,
        if opened { Outcome::Pass } else { Outcome::Fail },
        format!(
            "#{first} was open ({was}); after one press on #{second} the open list is {}",
            a.state()?.at("open_list")
        ),
        None,
        &a.shot_or_none("second-list"),
    );
    calm(a);
    Ok(())
}

/// The longest a dialog takes to show with "Reduce motion" on: the
/// short fade of the client is 140 ms, and a frame or two lie around it.
const REDUCED_FADE_MS: f64 = 200.0;

/// Sets the "Reduce motion" switch of the Appearance page.
fn set_reduce_motion(a: &Client, on: bool) -> Res<()> {
    open_page(a, "appearance")?;
    if (a.state()?.at("reduce_motion") == true) != on {
        a.click("settings-reduce-motion")?;
        a.wait_state("the motion setting", SOON, |state| {
            (state.at("reduce_motion") == true) == on
        })?;
    }
    calm(a);
    Ok(())
}

/// How the dialog about a passkey comes in. It asks the system nothing
/// before its own button is pressed, and it is cancelled here.
fn dialog_motion(a: &Client, name: &str) -> Res<Motion> {
    open_page(a, "keys")?;
    let pressed = press::press(a, "keys-add-passkey", name, &Area::Window)?;
    a.click_if_there("key-dialog-cancel")?;
    calm(a);
    Ok(pressed.motion)
}

/// "Reduce motion": with it on, what lies over the window fades shortly
/// or is there at once, and with it off it moves as designed.
fn reduced_motion(world: &World, a: &Client) -> Res<()> {
    open_page(a, "appearance")?;
    if !a.layout()?.has("settings-reduce-motion") {
        world.report.fail(
            "the Appearance page has \"Reduce motion\"",
            "there is no #settings-reduce-motion",
        );
        return Ok(());
    }
    set_reduce_motion(a, false)?;
    let full = dialog_motion(a, "dialog-with-motion")?;
    set_reduce_motion(a, true)?;
    let reduced = dialog_motion(a, "dialog-with-reduced-motion");
    // Off again whatever happened: the rest of the run judges motion.
    set_reduce_motion(a, false)?;
    let reduced = reduced?;
    let took = |motion: &Motion| motion.transit.map_or(0.0, |transit| transit.took_ms);
    let short = reduced.verdict() != Verdict::Animated || took(&reduced) <= REDUCED_FADE_MS;
    let shorter = full.verdict() != Verdict::Animated || took(&reduced) < took(&full);
    world.report.add(
        "with \"Reduce motion\" on a dialog fades shortly or is there at once",
        if short && shorter {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "with motion it took {:.0} ms ({}); reduced it took {:.0} ms ({})",
            took(&full),
            full.summary(),
            took(&reduced),
            reduced.summary()
        ),
        None,
        &[full.sheet.clone(), reduced.sheet.clone()],
    );
    screen::expect_animated(world, "a dialog comes in animated with motion on", &full);
    world.report.check(
        "\"Reduce motion\" is off again after its test",
        a.state()?.at("reduce_motion") != true,
        "",
    );
    Ok(())
}

/// The names of the rows of the list that the control `id` opens. The
/// list is closed again.
fn rows_of(a: &Client, id: &str) -> Res<Vec<String>> {
    a.click(id)?;
    let layout = a.wait_layout(&format!("the list of #{id}"), SOON, |layout| {
        layout.has("list-option-0")
    })?;
    let rows = (0..)
        .map(|index| format!("list-option-{index}-label"))
        .take_while(|label| layout.has(label))
        .map(|label| layout.text_in(&label))
        .collect();
    a.escape()?;
    if truthy(a.state()?.at("open_list")) {
        a.click(id)?;
    }
    Ok(rows)
}

/// The tone a test speaks into the virtual microphone, in Hz: none of
/// the tones the client makes itself.
const SPOKEN_HZ: f64 = 620.0;
/// How loud a tone must be in what the speakers were handed to count as
/// heard, and how quiet to count as not heard. A tone of 0.3 that runs
/// all the time comes out at about that; half a second of it in a second
/// at half.
const HEARD: f64 = 0.03;
const SILENT: f64 = 0.01;

/// What the generic audit does not say about the voice page: the two
/// tests, on the virtual devices of a driven client.
fn voice_page(world: &World, a: &Client) -> Res<()> {
    open_page(a, "voice-and-audio")?;
    // The lists name what the client runs on, and nothing of the machine.
    for (id, virtual_name) in [
        ("voice-input-device", "Virtual microphone"),
        ("voice-output-device", "Virtual speakers"),
    ] {
        let rows = rows_of(a, id)?;
        world.report.check(
            &format!(
                "#{id} lists the virtual device of a driven client and no device of the machine"
            ),
            rows.iter().any(|row| row.contains(virtual_name))
                && rows
                    .iter()
                    .all(|row| row.contains(virtual_name) || row.contains("System default")),
            format!("its rows: {}", rows.join(" | ")),
        );
    }

    // "Test microphone": the user hears their microphone.
    if !a.layout()?.has("voice-test-microphone") {
        world.report.fail(
            "the voice page has \"Test microphone\"",
            "there is no #voice-test-microphone",
        );
    } else {
        if a.state()?.at("voice.microphone_test") == true {
            a.click("voice-test-microphone")?;
        }
        let quiet = a.hears(SPOKEN_HZ, Duration::from_millis(400))?;
        let started = press::press(a, "voice-test-microphone", "test-microphone", &Area::Window)?;
        screen::discard(&started.motion);
        let on = a
            .wait_state("the microphone test to run", SOON, |state| {
                state.at("voice.microphone_test") == true
            })
            .is_ok();
        let label = a.layout()?.text_in("voice-test-microphone");
        world.report.add(
            "\"Test microphone\" starts the test and reads \"Stop test\"",
            if on && label.contains("Stop test") {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!("the button says \"{label}\"; {}", started.effect()),
            None,
            &a.shot_or_none("microphone-test"),
        );
        if on {
            a.sound(&json!({ "action": "speak", "hz": SPOKEN_HZ, "ms": 1600 }))?;
            // The meter follows what the microphone hears.
            let level = a
                .wait_state("the input level to rise", SOON, |state| {
                    state.at("voice.input_level").as_f64().unwrap_or(0.0) > 0.05
                })
                .map(|state| state.at("voice.input_level").as_f64().unwrap_or(0.0));
            world.report.check(
                "the input level rises while the microphone hears a tone",
                level.is_ok(),
                match &level {
                    Ok(level) => format!("the level is {level:.2}"),
                    Err(_) => format!("the level stays at {}", a.state()?.at("voice.input_level")),
                },
            );
            let heard = a.hears(SPOKEN_HZ, Duration::from_millis(900))?;
            world.report.check(
                "the microphone test plays the microphone to the speakers",
                heard >= HEARD && quiet <= SILENT,
                format!(
                    "a tone of {SPOKEN_HZ} Hz spoken into the virtual microphone is in what the virtual \
                     speakers were handed at {heard:.3}; before the test at {quiet:.3}"
                ),
            );
            a.click("voice-test-microphone")?;
            let off = a
                .wait_state("the microphone test to stop", SOON, |state| {
                    state.at("voice.microphone_test") == false
                })
                .is_ok();
            let label = a.layout()?.text_in("voice-test-microphone");
            world.report.check(
                "\"Stop test\" stops the test and reads \"Test microphone\" again",
                off && label.contains("Test microphone"),
                format!("the button says \"{label}\""),
            );
            a.sound(&json!({ "action": "speak", "hz": SPOKEN_HZ, "ms": 700 }))?;
            let after = a.hears(SPOKEN_HZ, Duration::from_millis(600))?;
            world.report.check(
                "after the test the microphone is not played any more",
                after <= SILENT,
                format!("the spoken tone is in what the speakers were handed at {after:.3}"),
            );
        }
    }

    // "Test output": a sound of the client's own on the speakers.
    if !a.layout()?.has("voice-test-output") {
        world.report.fail(
            "the voice page has \"Test output\"",
            "there is no #voice-test-output",
        );
        return Ok(());
    }
    a.sound(&json!({ "action": "listen" }))?;
    // The test sound lasts little more than a second: the press is not
    // recorded and the window is not waited for, or the test would be
    // over before it is looked at.
    let (x, y) = a.reach("voice-test-output")?.rect.center();
    a.click_at(x, y)?;
    let playing = a
        .wait_layout("the output test to play", SHORTLY, |layout| {
            layout.text_in("voice-test-output") == "Playing"
        })
        .is_ok();
    let state = a.state()?.at("voice.output_test").clone();
    let label = a.layout()?.text_in("voice-test-output");
    world.report.add(
        "\"Test output\" plays and reads \"Playing\"",
        if playing {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!("the button says \"{label}\"; the state says that the test runs: {state}"),
        None,
        &a.shot_or_none("output-test"),
    );
    let ended = a
        .wait_state("the output test to end", NETWORK, |state| {
            state.at("voice.output_test") == false
        })
        .is_ok();
    let heard = a.sound(&json!({ "action": "heard" }))?;
    let peak = heard["peak"].as_f64().unwrap_or(0.0);
    world.report.check(
        "the output test hands a sound to the speakers and ends by itself",
        ended && peak >= HEARD,
        format!(
            "the virtual speakers were handed {:.0} ms with a peak of {peak:.3}; the button says \"{}\"",
            heard["ms"].as_f64().unwrap_or(0.0),
            a.layout()?.text_in("voice-test-output")
        ),
    );
    Ok(())
}

/// The slowest a window may draw while it shows a live picture, in
/// frames a second, before the run says that it stutters.
const LIVE_FRAME_RATE: f64 = 20.0;

/// What the generic audit does not say about the video page: the camera
/// preview, the encoder, the bitrate.
fn video_page(world: &World, a: &Client) -> Res<()> {
    open_page(a, "video-and-sharing")?;
    let state = a.state()?;
    let encoder = state
        .at("video.encoder")
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let shown = a.layout()?.text_in("video-encoder");
    world.report.add(
        "the video page names the encoder",
        if encoder.trim().is_empty() || !shown.contains(encoder.trim()) {
            Outcome::Fail
        } else {
            Outcome::Pass
        },
        format!("the state says \"{encoder}\", the field shows \"{shown}\""),
        None,
        &a.shot_or_none("video-page-encoder"),
    );
    world.report.check(
        "the settings have no Language card",
        !a.layout()?.nodes.iter().any(|node| {
            node.text
                .as_deref()
                .is_some_and(|text| text.trim() == "Language")
        }),
        "",
    );

    // The cameras are test patterns, each with its modes.
    let cameras = rows_of(a, "video-camera")?;
    world.report.check(
        "the camera list names the test patterns of a driven client and no camera of the machine",
        !cameras.is_empty()
            && cameras
                .iter()
                .all(|row| row.to_lowercase().contains("pattern") || row.contains("No camera")),
        format!("its rows: {}", cameras.join(" | ")),
    );
    for (id, what, unit) in [
        ("video-camera-resolution", "resolutions", "x"),
        ("video-camera-frame-rate", "frame rates", "fps"),
    ] {
        let rows = rows_of(a, id)?;
        world.report.check(
            &format!("the camera offers its {what}"),
            !rows.is_empty()
                && rows.iter().all(|row| {
                    let row = row.to_lowercase();
                    row.contains(unit) || (unit == "x" && row.contains('\u{d7}'))
                }),
            format!("its rows: {}", rows.join(" | ")),
        );
    }

    second_list(world, a, "video-share-resolution", "video-share-frame-rate")?;
    open_page(a, "video-and-sharing")?;

    // The bitrate, in words, against what the roles of the user allow.
    let value = a.layout()?.text_in("video-bitrate-value");
    let hint = a.layout()?.text_in("video-bitrate-hint");
    let set = state.at("video.share_bitrate_mbps").as_f64();
    let limit = state.at("video.share_bitrate_limit_mbps").as_f64();
    let said = match (set, limit) {
        (Some(set), Some(limit)) if set > limit => {
            value.contains("sent") && hint.contains(&format!("{limit:.0} Mbps"))
        }
        (Some(set), _) => value.contains(&format!("{set:.0}")),
        _ => false,
    };
    world.report.check(
        "the bitrate says what is set, and what is sent when the roles allow less",
        said,
        format!(
            "set {set:?} Mbps, the roles allow {limit:?} Mbps; the page says \"{value}\" and \"{hint}\""
        ),
    );

    // The preview: a picture arrives, moves, and the window keeps drawing.
    if !a.layout()?.has("video-preview-toggle") {
        world.report.fail(
            "the video page has the camera preview",
            "there is no #video-preview-toggle",
        );
        return Ok(());
    }
    if state.at("video.camera_preview") == true {
        a.click("video-preview-toggle")?;
        a.wait_state("the preview to stop", SOON, |state| {
            state.at("video.camera_preview") != true
        })?;
    }
    let at_rest = a.frame_rate(Duration::from_millis(700))?;
    let started = press::press(a, "video-preview-toggle", "start-preview", &Area::Window)?;
    screen::discard(&started.motion);
    let live = a.wait_layout("the picture of the camera", NETWORK, |layout| {
        layout.has("video-preview-live")
    });
    world.report.add(
        "\"Start preview\" brings the picture of the camera",
        if live.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the preview says \"{}\"; {}",
            a.layout()?.text_in("video-preview-state"),
            started.effect()
        ),
        None,
        &a.shot_or_none("camera-preview"),
    );
    if live.is_ok() {
        // The frames of a camera are not frames a recording keeps (the
        // window draws them from what it laid out before): the picture
        // is looked at instead.
        let moving = super::share::smoothness(a, "video-preview-live")?;
        let rate = a.frame_rate(Duration::from_secs(1))?;
        let rest = a.rest()?;
        world.report.add(
            "the picture of the preview moves",
            if moving.pictures >= 8.0 {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!(
                "{:.1} different pictures a second, at {:.1} looks a second",
                moving.pictures, moving.looks
            ),
            None,
            &a.shot_or_none("camera-preview-moving"),
        );
        world.report.add(
            "the window keeps drawing while the camera preview runs",
            if rate >= LIVE_FRAME_RATE {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!(
                "it draws {rate:.0} frames a second with the preview on ({at_rest:.0} at rest); it says it \
                 needs to draw: {}, animates: {}",
                rest.needs_redraw, rest.animating
            ),
            None,
            &[],
        );
        // A list opens over the live picture. How it comes in is not
        // judged here: a recording keeps no frames of this window.
        let opened = press::press(
            a,
            "video-share-frame-rate",
            "list-beside-preview",
            &Area::Window,
        )?;
        screen::discard(&opened.motion);
        world.report.add(
            "a list opens while the preview runs",
            if truthy(opened.after.at("open_list")) && opened.layout.has("list-option-0") {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            opened.effect(),
            None,
            &a.shot_or_none("list-beside-preview"),
        );
        a.escape()?;
        a.click("video-preview-toggle")?;
        let stopped = a
            .wait_state("the preview to stop", SOON, |state| {
                state.at("video.camera_preview") != true
            })
            .is_ok();
        world.report.check(
            "\"Stop preview\" ends the preview",
            stopped && !a.layout()?.has("video-preview-live"),
            format!(
                "the preview says \"{}\"",
                a.layout()?.text_in("video-preview-state")
            ),
        );
    }
    Ok(())
}

pub fn keys(world: &mut World) -> Res<()> {
    let a = identity(world, "a", NAME_A)?;
    open_page(&a, "keys")?;

    // The recovery phrase, shown again.
    if a.layout()?.has("keys-show-recovery-phrase") {
        let shown = press::press(
            &a,
            "keys-show-recovery-phrase",
            "show-recovery-phrase",
            &Area::Window,
        )?;
        world.report.check(
            "\"Show recovery phrase\" opens its dialog",
            truthy(shown.after.at("key_dialog")),
            shown.effect(),
        );
        screen::expect_animated(world, "the key dialog comes in animated", &shown.motion);
        // Whatever the dialog asks before it shows the words.
        for _ in 0..2 {
            let layout = a.layout()?;
            if layout.has("phrase-word-1") || !layout.has("key-dialog-accept") {
                break;
            }
            a.click("key-dialog-accept")?;
        }
        let layout = a.layout()?;
        let words = super::phrase_shown(&layout);
        world.report.check(
            "the dialog shows the twelve words of the identity",
            words.len() == 12 && (world.facts.phrase.is_empty() || words == world.facts.phrase),
            format!("{} words are shown", words.len()),
        );
        if layout.has("key-dialog-copy") {
            a.click("key-dialog-copy")?;
            let clipboard = a.state()?.system["clipboard"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            world.report.check(
                "\"Copy\" of the dialog puts the phrase on the clipboard",
                !words.is_empty() && words.iter().all(|word| clipboard.contains(word.as_str())),
                "",
            );
        }
        calm(&a);
        for id in ["key-dialog-cancel", "key-dialog-accept"] {
            if truthy(a.state()?.at("key_dialog")) {
                let _ = a.click_if_there(id);
            }
        }
        world.report.check(
            "the key dialog closes",
            !truthy(a.state()?.at("key_dialog")),
            "",
        );
    } else {
        world.report.fail(
            "the keys page offers the recovery phrase",
            "there is no #keys-show-recovery-phrase",
        );
    }

    // Adding and removing keys is the work of the key scenarios, on
    // clients of their own (`keys.rs`).
    open_page(&a, "keys")?;
    if a.layout()?.has("keys-copy-fingerprint") {
        a.click("keys-copy-fingerprint")?;
        let clipboard = a.state()?.system["clipboard"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let bare = |text: &str| -> String {
            text.chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|character| character.to_ascii_uppercase())
                .collect()
        };
        let shown = bare(&a.layout()?.text_in("keys-fingerprint"));
        let copied = bare(&clipboard);
        world.report.check(
            "the fingerprint of the keys page can be copied",
            !copied.is_empty() && (copied.contains(&shown) || shown.contains(&copied)),
            "",
        );
    }
    Ok(())
}

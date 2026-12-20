//! Settings: every page, and the key dialogs.

use crate::client::{Area, Client, Res, SOON};
use crate::known;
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
fn open_page(client: &Client, page: &str) -> Res<()> {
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
            Some(known::OTHER_MOTION),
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
                skip: &["hotkeys-reset"],
                // A row like the rows of switches beside it; what it
                // holds is a slider, which is dragged below.
                inert: &["app-sound-volume-row"],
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
                // Back to the light the run started with.
                open_page(&a, page)?;
                let _ = a.click_if_there(&format!("light-{light}"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// What the generic audit does not say about the voice page.
fn voice_page(world: &World, a: &Client) -> Res<()> {
    open_page(a, "voice-and-audio")?;
    world.report.skip(
        "the lists of input and output devices name the machine's devices",
        "a client under test runs with --audio none and has no devices: whether the lists show real ones \
         cannot be seen here (the lists themselves are opened and audited above)",
    );
    for (id, what, known) in [
        (
            "voice-test-microphone",
            "Test microphone",
            known::TEST_MICROPHONE,
        ),
        ("voice-test-output", "Test output", known::OUTPUT),
    ] {
        if !a.layout()?.has(id) {
            world.report.fail(
                &format!("the voice page has \"{what}\""),
                format!("there is no #{id}"),
            );
            continue;
        }
        let pressed = press::press(a, id, &format!("press-{id}-again"), &Area::Window)?;
        world.report.add(
            &format!("\"{what}\" starts a test, or says why it cannot"),
            if pressed.did_something() {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            pressed.effect(),
            Some(known),
            std::slice::from_ref(&pressed.motion.sheet),
        );
        // A test that started is stopped again.
        if pressed.did_something() && !pressed.changed.iter().any(|field| field == "toasts") {
            let _ = a.click_if_there(id);
        }
    }
    Ok(())
}

/// What the generic audit does not say about the video page.
fn video_page(world: &World, a: &Client) -> Res<()> {
    open_page(a, "video-and-sharing")?;
    let state = a.state()?;
    let encoder = state
        .at("video.encoder")
        .as_str()
        .unwrap_or_default()
        .to_owned();
    world.report.add(
        "the video page names the encoder",
        if encoder.trim().is_empty() {
            Outcome::Fail
        } else {
            Outcome::Pass
        },
        if encoder.trim().is_empty() {
            "the encoder is empty in the state, and the page shows no name".to_owned()
        } else {
            format!("the encoder is \"{encoder}\"")
        },
        Some(known::ENCODER),
        &a.shot_or_none("video-page-encoder"),
    );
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
        screen::expect_animated(
            world,
            "the key dialog comes in animated",
            &shown.motion,
            Some(known::OTHER_MOTION),
        );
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

    // Another key for the same identity.
    for (id, what, known) in [
        ("keys-add-passkey", "a passkey", known::PASSKEY),
        (
            "keys-add-hardware-key",
            "a hardware key",
            known::HARDWARE_KEY,
        ),
    ] {
        open_page(&a, "keys")?;
        if !a.layout()?.has(id) {
            world.report.fail(
                &format!("the keys page offers to add {what}"),
                format!("there is no #{id}"),
            );
            continue;
        }
        let pressed = press::press(&a, id, &format!("press-{id}"), &Area::Window)?;
        let layout = a.layout()?;
        let state = a.state()?;
        let shot = a.shot_or_none(&format!("add-{id}"));
        if layout.has("key-dialog-problem") {
            world.report.add(
                &format!("{what} can be added to the identity"),
                Outcome::Fail,
                format!("the dialog says: {}", layout.text_in("key-dialog-problem")),
                Some(known),
                &shot,
            );
        } else if truthy(state.at("key_dialog")) {
            // A dialog that waits for a real authenticator: this run
            // has none and must not ask the machine for one.
            world.report.skip(
                &format!("{what} can be added to the identity"),
                format!(
                    "the dialog opened and waits for an authenticator, which a run without the machine's \
                     devices cannot give: {}",
                    layout.text_in("dialog-layer")
                ),
            );
        } else {
            world.report.add(
                &format!("{what} can be added to the identity"),
                Outcome::Fail,
                pressed.effect(),
                Some(known),
                &shot,
            );
        }
        screen::discard(&pressed.motion);
        calm(&a);
        if truthy(a.state()?.at("key_dialog")) {
            let _ = a.click_if_there("key-dialog-cancel");
        }
    }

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

//! The first run of a client, and a second device that restores the
//! identity.

use std::time::{Duration, Instant};

use crate::client::{Area, Client, NETWORK, Res, SOON};
use crate::known;
use crate::png;
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
use crate::world::{NAME_A, World};

use super::{calm, identity, phrase_shown};

/// The letters and digits of a fingerprint, to compare two spellings.
fn bare(fingerprint: &str) -> String {
    fingerprint
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_uppercase())
        .collect()
}

/// Closes the dialog that says why a key home cannot be used. When
/// neither Escape nor a press beside it does, the dialog's own way out
/// is taken, which keeps the key on this device: then the identity is
/// made, and the answer is yes.
fn leave_refusal(world: &World, a: &Client, what: &str) -> Res<bool> {
    if !truthy(a.state()?.at("key_dialog")) {
        return Ok(false);
    }
    a.escape()?;
    let mut open = truthy(a.state()?.at("key_dialog"));
    world.report.check(
        &format!("Escape closes the dialog that refuses: {what}"),
        !open,
        if open { "the dialog is still open" } else { "" },
    );
    if open {
        let (x, y) = screen::beside(&a.layout()?);
        a.click_at(x, y)?;
        a.settle();
        open = truthy(a.state()?.at("key_dialog"));
        world.report.check(
            &format!("a press beside it closes the dialog that refuses: {what}"),
            !open,
            if open { "the dialog is still open" } else { "" },
        );
    }
    if !open {
        return Ok(false);
    }
    a.click("key-dialog-alternative")?;
    let made = a.wait_id("backup-written").is_ok();
    world.report.check(
        &format!("the other way the dialog offers leads on, after: {what}"),
        made,
        "\"Keep it on this device\" makes the identity on this device",
    );
    Ok(made)
}

/// Tries to make the identity in a key home that is not this device and
/// says whether it worked. Leaves the create card as it was when it did
/// not.
fn try_home(world: &World, a: &Client, home: &str, what: &str, known: &'static str) -> Res<bool> {
    let pressed = press::press(
        a,
        home,
        &format!("choose-{home}"),
        &Area::Element {
            id: "create-card".to_owned(),
            margin: 0.0,
        },
    )?;
    world.report.check(
        &format!("\"{what}\" can be chosen as the home of the key"),
        pressed.did_something(),
        pressed.effect(),
    );
    screen::expect_animated(
        world,
        &format!("choosing \"{what}\" is animated"),
        &pressed.motion,
        Some(known::OTHER_MOTION),
    );
    a.click("create-identity")?;
    let deadline = Instant::now() + NETWORK;
    loop {
        let state = a.state()?;
        let layout = a.layout()?;
        if layout.has("backup-written") || !truthy(state.at("onboarding")) {
            world.report.pass(
                &format!("an identity is created in: {what}"),
                "the recovery phrase is shown next",
            );
            return Ok(true);
        }
        let refused = truthy(state.at("key_dialog"))
            || state
                .at("toasts")
                .to_string()
                .to_lowercase()
                .contains("key");
        if refused || Instant::now() >= deadline {
            let said = if layout.has("key-dialog") {
                layout.text_in("key-dialog")
            } else if refused {
                state.at("toasts").to_string()
            } else {
                "nothing happened".to_owned()
            };
            world.report.add(
                &format!("an identity is created in: {what}"),
                Outcome::Fail,
                format!("no identity was made; the window says: {said}"),
                Some(known),
                &a.shot_or_none(&format!("create-in-{home}")),
            );
            return leave_refusal(world, a, what);
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

/// The create card, as far as it goes before the identity is made.
fn create_card(world: &mut World, a: &Client) -> Res<bool> {
    screen::audit_layouts(
        world,
        a,
        &Screen {
            name: "onboarding",
            ..Screen::default()
        },
    )?;
    let layout = a.layout()?;
    world.report.check(
        "\"Create identity\" waits for a name",
        layout
            .by_id("create-identity")
            .is_some_and(|button| button.has_class("inert")),
        "the button is inert while the name is empty",
    );
    a.fill("create-name-input", NAME_A)?;
    let layout = a.layout()?;
    world.report.check(
        "a name in Cyrillic and Latin letters is typed",
        layout.text_in("create-name-input").contains(NAME_A)
            && layout
                .by_id("create-identity")
                .is_some_and(|button| !button.has_class("inert")),
        format!(
            "the field shows \"{}\"",
            layout.text_in("create-name-input")
        ),
    );

    // A picture: the file dialog is asked, the picture is cropped.
    let picture = world.scratch_file("portrait.png", &png::picture(256))?;
    a.answer_dialog("open_picture", &[&picture])?;
    let pressed = press::press(a, "create-picture", "create-picture", &Area::Window)?;
    world.report.check(
        "the picture of the new identity asks for a file",
        pressed.system_changed,
        pressed.effect(),
    );
    if a.wait_id("crop-save").is_ok() {
        screen::audit_overlay(world, a, "the crop dialog")?;
        screen::expect_animated(
            world,
            "the crop dialog comes in animated",
            &pressed.motion,
            Some(known::OTHER_MOTION),
        );
        a.click("crop-save")?;
        a.wait_gone("crop-save")?;
        world.report.check(
            "the chosen picture is on the create card",
            truthy(
                a.state()?.at("onboarding")["CreateIdentity"]
                    .get("picture")
                    .unwrap_or(&serde_json::Value::Null),
            ) || a.layout()?.has("create-picture-badge"),
            "",
        );
    } else {
        world.report.fail(
            "the chosen picture can be cropped",
            "no crop dialog came after the file was chosen",
        );
        calm(a);
    }

    // The homes of the key other than this device.
    for (home, what, known) in [
        ("key-home-passkey", "Passkey", known::PASSKEY),
        ("key-home-hardware-key", "Hardware key", known::HARDWARE_KEY),
    ] {
        if !a.layout()?.has(home) {
            world.report.fail(
                &format!("the create card offers: {what}"),
                format!("there is no #{home}"),
            );
            continue;
        }
        if try_home(world, a, home, what, known)? {
            return Ok(true);
        }
        calm(a);
        if !a.layout()?.has("create-identity") {
            return Err("the create card went away after a key home refused".into());
        }
    }
    a.click("key-home-device")?;
    a.click("create-identity")?;
    a.wait_id("backup-written")?;
    world
        .report
        .pass("an identity is created on this device", "");
    Ok(true)
}

/// The card with the recovery phrase.
fn backup_card(world: &mut World, a: &Client) -> Res<()> {
    screen::audit_layouts(
        world,
        a,
        &Screen {
            name: "recovery phrase",
            ..Screen::default()
        },
    )?;
    let words = phrase_shown(&a.layout()?);
    world.report.check(
        "the recovery phrase has twelve words",
        words.len() == 12 && words.iter().all(|word| word.len() >= 3),
        format!("{} words are shown", words.len()),
    );
    world.facts.phrase.clone_from(&words);

    // Not before the user says it is written down.
    a.click("backup-continue")?;
    world.report.check(
        "\"Continue\" waits until the phrase is written down",
        a.layout()?.has("backup-written"),
        "a press before the switch leaves the card",
    );

    let copied = press::press(a, "backup-copy", "backup-copy", &Area::Window)?;
    let clipboard = copied.after.system["clipboard"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    world.report.check(
        "\"Copy\" puts the phrase on the clipboard",
        !words.is_empty() && words.iter().all(|word| clipboard.contains(word.as_str())),
        if clipboard.is_empty() {
            "the clipboard is empty".to_owned()
        } else {
            "the clipboard holds the twelve words".to_owned()
        },
    );
    screen::discard(&copied.motion);

    let file = world.work.join("files").join("recovery-phrase.txt");
    std::fs::create_dir_all(world.work.join("files"))?;
    a.answer_dialog("save_recovery_phrase", &[&file])?;
    let saved = press::press(a, "backup-save", "backup-save", &Area::Window)?;
    let written = std::fs::read_to_string(&file).unwrap_or_default();
    world.report.check(
        "\"Save as file\" writes the phrase where the dialog says",
        saved.system_changed
            && !words.is_empty()
            && words.iter().all(|word| written.contains(word.as_str())),
        if written.is_empty() {
            format!("no file was written ({})", saved.effect())
        } else {
            "the file holds the twelve words".to_owned()
        },
    );
    screen::discard(&saved.motion);

    let switched = press::press(
        a,
        "backup-written",
        "backup-written",
        &Area::Element {
            id: "backup-written".to_owned(),
            margin: 6.0,
        },
    )?;
    world.report.check(
        "the \"written down\" switch toggles",
        switched.did_something(),
        switched.effect(),
    );
    screen::expect_animated(
        world,
        "the \"written down\" switch moves when toggled",
        &switched.motion,
        Some(known::SWITCH_MOTION),
    );
    let done = press::press(a, "backup-continue", "backup-continue", &Area::Window)?;
    a.wait_state("Home after the backup", SOON, |state| {
        !truthy(state.at("onboarding"))
    })?;
    world.report.pass("\"Continue\" leads to Home", "");
    screen::expect_animated(
        world,
        "the change from onboarding to Home is animated",
        &done.motion,
        Some(known::OTHER_MOTION),
    );
    Ok(())
}

/// Where the window is: not where the person at this machine works.
pub fn out_of_the_way(world: &World, client: &Client) -> Res<()> {
    let wrong = client.strayed()?;
    world.report.check(
        &format!(
            "the window of client {} is not in front and not on the main monitor",
            client.name
        ),
        wrong.is_none(),
        wrong.unwrap_or_default(),
    );
    Ok(())
}

pub fn first_run(world: &mut World) -> Res<()> {
    let a = world.client("a")?;
    screen::home_size(&a)?;
    out_of_the_way(world, &a)?;
    if !truthy(a.state()?.at("onboarding")) {
        world
            .report
            .skip("first run", "client a has an identity already in this run");
        return Ok(());
    }
    a.wait_id("create-name-input")?;
    if create_card(world, &a)? && a.layout()?.has("backup-written") {
        backup_card(world, &a)?;
    }
    let layout = a.wait_id("home-fingerprint")?;
    world.facts.fingerprint = layout.text_in("home-fingerprint");
    world.report.check(
        "Home shows the fingerprint of the new key",
        bare(&world.facts.fingerprint).len() >= 8,
        world.facts.fingerprint.clone(),
    );
    Ok(())
}

pub fn restore(world: &mut World) -> Res<()> {
    let a = identity(world, "a", NAME_A)?;
    if world.facts.phrase.len() != 12 {
        world.report.skip(
            "restore from the recovery phrase",
            "the phrase of client a was not read in this run",
        );
        return Ok(());
    }
    if a.state()?.at("switcher.view") != "Home" {
        a.click("switch-home")?;
    }
    let fingerprint = a.wait_id("home-fingerprint")?.text_in("home-fingerprint");

    let c = world.client("c")?;
    screen::home_size(&c)?;
    out_of_the_way(world, &c)?;
    c.wait_id("create-restore")?;
    let opened = press::press(&c, "create-restore", "open-restore", &Area::Window)?;
    c.wait_id("restore-phrase-input")?;
    world
        .report
        .pass("\"Restore\" opens the restore card", opened.effect());
    screen::expect_animated(
        world,
        "the restore card comes in animated",
        &opened.motion,
        Some(known::OTHER_MOTION),
    );
    screen::audit_layouts(
        world,
        &c,
        &Screen {
            name: "restore",
            ..Screen::default()
        },
    )?;

    // Words that are no phrase are not accepted.
    c.click("restore-phrase-input")?;
    c.type_text("apple banana cherry")?;
    c.click("restore-accept")?;
    std::thread::sleep(Duration::from_millis(400));
    let layout = c.layout()?;
    world.report.check(
        "three words are not taken for a recovery phrase",
        !layout.has("restore-fingerprint") && truthy(c.state()?.at("onboarding")),
        format!(
            "the card says: {} {}",
            layout.text_in("restore-progress"),
            layout.text_in("restore-error")
        ),
    );
    c.click("restore-phrase-input")?;
    c.key("a", &["ctrl"])?;
    c.key("Backspace", &[])?;
    c.paste(&world.facts.phrase.join(" "))?;
    let filled = c
        .wait_layout("the twelve words in their boxes", SOON, |layout| {
            layout.text_in("restore-progress").starts_with("12 of 12")
        })
        .is_ok();
    world.report.check(
        "a pasted phrase fills the twelve boxes",
        filled,
        c.layout()?.text_in("restore-progress"),
    );
    c.click("restore-accept")?;
    let layout = c.wait_layout("the key of the pasted phrase", NETWORK, |layout| {
        layout.has("restore-fingerprint")
    })?;
    let found = layout.text_in("restore-fingerprint");
    world.report.check_known(
        "the pasted phrase finds the same key",
        bare(&found) == bare(&fingerprint)
            || bare(&found).len() >= 8 && bare(&fingerprint).starts_with(&bare(&found)),
        format!("client a has {fingerprint}; the restore card shows {found}"),
        None,
        &c.shot_or_none("restore-found"),
    );
    c.click("restore-accept")?;
    let deadline = Instant::now() + NETWORK;
    while truthy(c.state()?.at("onboarding")) {
        // A restored identity may ask for a name or show its phrase
        // again: go on through whatever it asks.
        let layout = c.layout()?;
        if layout.has("backup-written") {
            c.click("backup-written")?;
            c.click("backup-continue")?;
        } else if layout.has("create-name-input") && layout.has("create-identity") {
            c.fill("create-name-input", "Restored")?;
            c.click("create-identity")?;
        }
        if Instant::now() >= deadline {
            return Err("the restore did not lead out of onboarding".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let restored = c.wait_id("home-fingerprint")?.text_in("home-fingerprint");
    world.report.check(
        "the restored identity has the fingerprint of the first device",
        bare(&restored) == bare(&fingerprint),
        format!("first device {fingerprint}, second device {restored}"),
    );

    // The window closes as its close button asks, and the program ends.
    let clean = c.close()?;
    world.report.check(
        "a client asked to close ends by itself, cleanly",
        clean,
        "the window was asked to close; the process ended with success within 15 s",
    );
    world.stop_client("c");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_spellings_of_a_fingerprint_compare() {
        assert_eq!(bare("e6:8c c8-48"), "E68CC848");
        assert_eq!(bare("E6:8C:C8:48"), bare("e68c c848"));
    }
}

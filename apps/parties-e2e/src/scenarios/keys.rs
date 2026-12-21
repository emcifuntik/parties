//! Passkeys and hardware keys, on the authenticator a driven client has
//! in place of the system's.
//!
//! A driven client never reaches the passkey interface of the system:
//! its authenticator is in memory and answers at once, as a user who
//! consents (`system_authenticator`). A test makes it fail the next
//! request the way the system would, lets a request wait so that it can
//! be cancelled, and puts a credential on it: the passkey of another
//! device, or the hardware key that was "plugged in" before the client
//! was started again, since what the authenticator holds goes with the
//! process as an unplugged key does.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::client::{Client, NETWORK, Res, SOON};
use crate::press::truthy;
use crate::report::Outcome;
use crate::screen;
use crate::world::World;

use super::settings::open_page;
use super::{calm, phrase_shown};

/// A failure of the authenticator, and the title of the dialog that
/// says it.
struct Failure {
    error: &'static str,
    /// `version` of `too_old`, `code` of `failed`.
    number: Option<(&'static str, u64)>,
    title: &'static str,
}

const fn failure(error: &'static str, title: &'static str) -> Failure {
    Failure {
        error,
        number: None,
        title,
    }
}

/// What can go wrong with a passkey, each with its own words.
const PASSKEY_FAILURES: [Failure; 7] = [
    failure("no_prf", "This passkey cannot hold your key"),
    failure("no_authenticator", "Nothing answered for the passkey"),
    failure("timeout", "The request ran out of time"),
    failure("unsupported", "This passkey cannot be used"),
    Failure {
        error: "too_old",
        number: Some(("version", 3)),
        title: "Windows needs an update for this",
    },
    failure("unavailable", "Passkeys are not available here"),
    Failure {
        error: "failed",
        number: Some(("code", 0x8009_0027)),
        title: "Windows could not finish",
    },
];

/// What can go wrong with a hardware key.
const HARDWARE_KEY_FAILURES: [Failure; 6] = [
    failure("no_authenticator", "No security key found"),
    failure("no_prf", "This security key cannot hold your key"),
    failure("pin_invalid", "Wrong PIN"),
    failure("pin_blocked", "The security key is locked"),
    failure("full", "The security key is full"),
    failure("timeout", "The request ran out of time"),
];

/// Makes the next request to the authenticator fail (`action` is
/// `fail_next` for the making of a credential, `fail_next_ask` for the
/// use of one).
fn fail(client: &Client, action: &str, failure: &Failure) -> Res<()> {
    let mut step = json!({ "action": action, "error": failure.error });
    if let Some((name, number)) = failure.number {
        step[name] = json!(number);
    }
    client.authenticator(&step)?;
    Ok(())
}

/// The credentials the authenticator of the client holds.
fn credentials(client: &Client) -> Res<Vec<Value>> {
    Ok(client.keys_state()?["credentials"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

/// Puts a credential another authenticator made on this one: the same
/// passkey on another device, the same hardware key plugged in again.
fn plug_in(client: &Client, credential: &Value) -> Res<()> {
    client.authenticator(&json!({
        "action": "add_credential",
        "id": credential["id"],
        "seed": credential["seed"],
        "roaming": credential["roaming"],
    }))?;
    Ok(())
}

/// The letters and digits of a fingerprint.
fn bare(fingerprint: &str) -> String {
    fingerprint
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_uppercase())
        .collect()
}

/// Waits for the dialog with `title` that says a failure, and checks its
/// words. `named` is what the failure is called in the step.
fn problem_shows(
    world: &World,
    client: &Client,
    what: &str,
    named: &str,
    title: &str,
) -> Res<bool> {
    let shown = client.wait_layout(&format!("the dialog \"{title}\""), SOON, |layout| {
        layout.has("key-dialog-problem") && layout.text_in("key-dialog-title") == title
    });
    let layout = client.layout()?;
    let said = if layout.has("key-dialog-title") {
        format!(
            "the dialog says \"{}\" with \"{}\" and \"{}\"",
            layout.text_in("key-dialog-title"),
            layout.text_in("key-dialog-alternative"),
            layout.text_in("key-dialog-accept")
        )
    } else {
        format!(
            "no dialog came; the notices say {}",
            client.state()?.at("toasts")
        )
    };
    world.report.add(
        &format!("{what}: \"{named}\" has its own dialog: {title}"),
        if shown.is_ok() && layout.text_in("key-dialog-accept").contains("Try again") {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        said,
        None,
        &client.shot_or_none(&format!("key-problem-{named}")),
    );
    Ok(shown.is_ok())
}

/// The create card with a name, and `home` chosen as where the key
/// lives.
fn at_create_card(client: &Client, name: &str, home: &str) -> Res<()> {
    client.wait_id("create-name-input")?;
    client.fill("create-name-input", name)?;
    client.click(home)?;
    Ok(())
}

/// Every failure of the authenticator while an identity is created:
/// each shows its dialog, "Try again" asks again, and the way around
/// keeps the key on this device.
fn refusals_at_create(
    world: &mut World,
    client: &Client,
    what: &str,
    failures: &[Failure],
) -> Res<()> {
    for (index, failure) in failures.iter().enumerate() {
        fail(client, "fail_next", failure)?;
        // The first is asked for by the card, the others by "Try again"
        // of the dialog before.
        if client.layout()?.has("key-dialog-accept") {
            client.click("key-dialog-accept")?;
        } else {
            client.click("create-identity")?;
        }
        let shown = problem_shows(world, client, what, failure.error, failure.title)?;
        if index == 0 && shown {
            screen::audit_overlay(
                world,
                client,
                &format!("the dialog of a failed key ({what})"),
            )?;
        }
    }
    world.report.check(
        &format!("{what}: no identity was made while the authenticator failed"),
        truthy(client.state()?.at("onboarding")),
        "",
    );
    // The way around.
    let layout = client.layout()?;
    if layout.has("key-dialog-alternative") {
        let label = layout.text_in("key-dialog-alternative");
        client.click("key-dialog-alternative")?;
        let state = client.state()?;
        world.report.check(
            &format!("{what}: \"{label}\" closes the dialog and keeps the key on this device"),
            label == "Keep it on this device"
                && !truthy(state.at("key_dialog"))
                && state.at("onboarding")["Create"]["home"] == "Device",
            format!(
                "the home of the key is now {}",
                state.at("onboarding")["Create"]["home"]
            ),
        );
    }
    Ok(())
}

/// The user cancels in the system's own dialog: a notice says that
/// nothing was made, and no dialog comes.
fn cancelled_by_the_system(world: &World, client: &Client, what: &str) -> Res<()> {
    let before = notices(client)?;
    client.authenticator(&json!({ "action": "fail_next", "error": "cancelled" }))?;
    client.click("create-identity")?;
    let notice = new_notice(client, &before);
    let state = client.state()?;
    world.report.check(
        &format!(
            "{what}: a request the user cancels in the system's dialog ends with a notice and no dialog"
        ),
        !truthy(state.at("key_dialog"))
            && truthy(state.at("onboarding"))
            && notice.as_deref().is_some_and(|text| text.contains("Cancelled")),
        format!("the dialog is {}, the notice is {notice:?}", state.at("key_dialog")),
    );
    Ok(())
}

/// "Cancel" of the dialog that waits for the system ends the request.
fn cancel_while_waiting(world: &mut World, client: &Client, what: &str, title: &str) -> Res<()> {
    client.authenticator(&json!({ "action": "waits", "on": true }))?;
    client.click("create-identity")?;
    let waiting = client.wait_state("the dialog that waits for the key", SOON, |state| {
        state.at("key_dialog")["Waiting"].is_object()
            && state.system["authenticator"]["waiting"] == true
    });
    let layout = client.layout()?;
    world.report.add(
        &format!("{what}: while the system asks, a dialog says so and offers \"Cancel\""),
        if waiting.is_ok()
            && layout.text_in("key-dialog-title") == title
            && layout.has("key-dialog-cancel")
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the dialog says \"{}\"; the authenticator waits: {}",
            layout.text_in("key-dialog-title"),
            client.keys_state()?["waiting"]
        ),
        None,
        &client.shot_or_none("key-waiting"),
    );
    if waiting.is_ok() {
        screen::audit_overlay(world, client, &format!("the dialog that waits ({what})"))?;
        let before = notices(client)?;
        client.click("key-dialog-cancel")?;
        let ended = client
            .wait_state("the request to end", SOON, |state| {
                !truthy(state.at("key_dialog")) && state.system["authenticator"]["waiting"] == false
            })
            .is_ok();
        let keys = client.keys_state()?;
        let cancelled = keys["calls"]
            .as_array()
            .is_some_and(|calls| calls.iter().any(|call| call["call"] == "cancel"));
        let notice = new_notice(client, &before);
        world.report.check(
            &format!("{what}: \"Cancel\" ends the request without a word, and no identity is made"),
            ended && cancelled && notice.is_none() && truthy(client.state()?.at("onboarding")),
            format!(
                "the authenticator was told to cancel: {cancelled}; it holds {} credentials; a notice came: \
                 {notice:?}",
                keys["credentials"].as_array().map_or(0, Vec::len)
            ),
        );
    }
    client.authenticator(&json!({ "action": "waits", "on": false }))?;
    calm(client);
    Ok(())
}

/// Goes on from a create or restore that was accepted until Home shows,
/// through the card of the recovery phrase when one comes. Answers with
/// the words of the phrase, if any were shown.
fn through_to_home(client: &Client) -> Res<Vec<String>> {
    let deadline = Instant::now() + NETWORK;
    let mut words = Vec::new();
    while truthy(client.state()?.at("onboarding")) {
        let layout = client.layout()?;
        if layout.has("key-dialog-problem") {
            return Err(format!(
                "[{}] the key was refused: {}",
                client.name,
                layout.text_in("key-dialog-title")
            )
            .into());
        }
        if layout.has("backup-written") {
            words = phrase_shown(&layout);
            client.click("backup-written")?;
            client.click("backup-continue")?;
        } else if layout.has("restore-fingerprint") && layout.has("restore-accept") {
            client.click("restore-accept")?;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "[{}] onboarding did not end within {NETWORK:?}; it shows: {}",
                client.name,
                layout.text_in("onboarding")
            )
            .into());
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    client.wait_id("home-fingerprint")?;
    Ok(words)
}

/// The ids of the rows of the keys the Keys page lists.
fn listed_keys(client: &Client) -> Res<Vec<String>> {
    Ok(client
        .layout()?
        .with_prefix("key-")
        .into_iter()
        .filter_map(|node| node.id.clone())
        .filter(|id| {
            id.strip_prefix("key-").is_some_and(|rest| {
                !rest.is_empty() && rest.chars().all(|character| character.is_ascii_digit())
            })
        })
        .collect())
}

/// Opens the restore card of a client that has no identity yet and
/// chooses how the key was kept.
fn at_restore_card(client: &Client, method: &str) -> Res<()> {
    client.wait_id("create-restore")?;
    client.click("create-restore")?;
    client.wait_id("restore-card")?;
    client.click(&format!("restore-{method}"))?;
    Ok(())
}

/// A second device gets the identity from the key that holds it.
fn restore_with_key(
    world: &mut World,
    name: &str,
    what: &str,
    method: &str,
    missing: &str,
    credential: &Value,
    fingerprint: &str,
) -> Res<()> {
    let device = world.client(name)?;
    screen::home_size(&device)?;
    at_restore_card(&device, method)?;
    // The key is not at hand: this device's authenticator has none.
    device.click("restore-accept")?;
    let step = format!("restore from {what}");
    if problem_shows(world, &device, &step, "no credential", missing)? {
        let label = device.layout()?.text_in("key-dialog-alternative");
        device.click("key-dialog-alternative")?;
        let layout = device.layout()?;
        world.report.check(
            &format!("{step}: \"{label}\" leads to the recovery phrase"),
            label == "Use recovery phrase instead" && layout.has("restore-phrase-input"),
            "",
        );
    }
    calm(&device);
    plug_in(&device, credential)?;
    device.click(&format!("restore-{method}"))?;
    device.click("restore-accept")?;
    let restored = through_to_home(&device).map(|_| ());
    let shown = device.layout()?.text_in("home-fingerprint");
    world.report.add(
        &format!("a second device restores the identity from {what}"),
        if restored.is_ok() && bare(&shown) == bare(fingerprint) {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        match &restored {
            Ok(()) => format!("the first device has {fingerprint}, the second {shown}"),
            Err(fault) => fault.to_string(),
        },
        None,
        &device.shot_or_none(&format!("restored-from-{method}")),
    );
    calm(&device);
    drop(device);
    world.stop_client(name);
    Ok(())
}

/// What a first run in a key home is made of.
struct FirstRun<'a> {
    /// The client's name in the run.
    name: &'a str,
    /// The name of the identity.
    display: &'a str,
    /// The id of the key home on the create card.
    home: &'a str,
    /// "in a passkey", "on a hardware key".
    what: &'a str,
    failures: &'a [Failure],
    /// The title of the dialog that waits for the system.
    waiting_title: &'a str,
}

/// The first run of a client whose key lives in a passkey or on a
/// hardware key, through every failure, to Home. Answers with the
/// client, its fingerprint and the words of its recovery phrase.
fn first_run_in(world: &mut World, run: &FirstRun<'_>) -> Res<(Arc<Client>, String, Vec<String>)> {
    let FirstRun { name, what, .. } = *run;
    let client = world.client(name)?;
    screen::home_size(&client)?;
    if !truthy(client.state()?.at("onboarding")) {
        let fingerprint = client
            .wait_id("home-fingerprint")?
            .text_in("home-fingerprint");
        return Ok((client, fingerprint, Vec::new()));
    }
    at_create_card(&client, run.display, run.home)?;
    refusals_at_create(world, &client, what, run.failures)?;
    calm(&client);
    client.click(run.home)?;
    cancelled_by_the_system(world, &client, what)?;
    cancel_while_waiting(world, &client, what, run.waiting_title)?;

    client.click(run.home)?;
    client.click("create-identity")?;
    let words = through_to_home(&client);
    let keys = client.keys_state()?;
    let asked: Vec<&str> = keys["calls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|call| call["call"].as_str())
        .collect();
    world.report.add(
        &format!("an identity is created {what}"),
        if words.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        match &words {
            Ok(words) => format!(
                "Home shows; a recovery phrase of {} words was shown first; the authenticator holds {} \
                 credential(s) and was asked: {}",
                words.len(),
                keys["credentials"].as_array().map_or(0, Vec::len),
                asked.join(", ")
            ),
            Err(fault) => fault.to_string(),
        },
        None,
        &client.shot_or_none(&format!("created-{name}")),
    );
    let words = words?;
    // A key in a passkey has a recovery phrase to write down; a key on a
    // hardware key has none (doc 13, 6.7 and 7.2).
    let wanted = if what == "in a passkey" { 12 } else { 0 };
    world.report.check(
        &format!("the first run of an identity {what} shows {wanted} words to write down"),
        words.len() == wanted,
        format!("{} words were shown", words.len()),
    );
    let fingerprint = client.layout()?.text_in("home-fingerprint");
    world.report.check(
        &format!("Home shows the fingerprint of the identity {what}"),
        bare(&fingerprint).len() >= 8,
        fingerprint.clone(),
    );
    Ok((client, fingerprint, words))
}

/// The ids of the notices that show.
fn notices(client: &Client) -> Res<Vec<u64>> {
    Ok(client
        .state()?
        .at("toasts")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|toast| toast["id"].as_u64())
        .collect())
}

/// The text of a notice that came since `before`, waited for a moment.
fn new_notice(client: &Client, before: &[u64]) -> Option<String> {
    let came = |state: &crate::client::State| -> Option<String> {
        state
            .at("toasts")
            .as_array()?
            .iter()
            .find(|toast| toast["id"].as_u64().is_some_and(|id| !before.contains(&id)))
            .and_then(|toast| toast["text"].as_str())
            .map(str::to_owned)
    };
    client
        .wait_state("a notice", Duration::from_millis(1500), |state| {
            came(state).is_some()
        })
        .ok()
        .and_then(|state| came(&state))
}

/// "Show recovery phrase" of the Keys page: the words, or a notice that
/// says why there are none.
/// What the authenticator of `client` was asked so far, by kind of call.
fn asks(client: &Client) -> Res<usize> {
    Ok(client.keys_state()?["calls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|call| call["call"] == "ask")
        .count())
}

/// "Show recovery phrase". A key in a passkey has a phrase (doc 13, 7.2):
/// it was written down at the first run, and it is shown again only after
/// the passkey was asked once more. A key on a hardware key has none
/// (6.7): a notice says so.
fn recovery_phrase(world: &World, client: &Client, what: &str, words: &[String]) -> Res<()> {
    open_page(client, "keys")?;
    if !client.layout()?.has("keys-show-recovery-phrase") {
        world.report.fail(
            &format!("the Keys page of an identity {what} has \"Show recovery phrase\""),
            "there is no #keys-show-recovery-phrase",
        );
        return Ok(());
    }
    let in_passkey = what == "in a passkey";
    let before = notices(client)?;
    let asked = asks(client)?;
    client.click("keys-show-recovery-phrase")?;
    if in_passkey {
        // The passkey answers first; the words come after it.
        let _ = client.wait_layout("the recovery phrase", SOON, |layout| {
            layout.has("phrase-word-1")
        });
    }
    let refused = new_notice(client, &before);
    let shown = phrase_shown(&client.layout()?);
    let asked = asks(client)?.saturating_sub(asked);
    let (ok, said) = match (&refused, shown.len()) {
        (Some(notice), 0) => (
            !in_passkey && notice.contains("recovery phrase"),
            format!("it is refused with the notice \"{notice}\""),
        ),
        (None, 12) => (
            if in_passkey {
                shown == words && asked == 1
            } else {
                words.is_empty() || shown == words
            },
            format!(
                "12 words are shown; {} were shown at the first run; the authenticator was asked {asked} time(s) for them",
                words.len()
            ),
        ),
        (notice, count) => (
            false,
            format!("{count} words are shown and the notice is {notice:?}"),
        ),
    };
    world.report.add(
        &format!(
            "\"Show recovery phrase\" of an identity {what} shows the phrase or says why there is none"
        ),
        if ok { Outcome::Pass } else { Outcome::Fail },
        said,
        None,
        &client.shot_or_none("show-recovery-phrase"),
    );
    if truthy(client.state()?.at("key_dialog")) {
        client.click_if_there("key-dialog-accept")?;
    }
    calm(client);
    Ok(())
}

/// A hardware key that does not answer, then one that does: it is
/// stored, named and listed. Answers with the id of its row.
fn add_hardware_key(world: &mut World, client: &Client, name: &str) -> Res<Option<String>> {
    open_page(client, "keys")?;
    let at_first = listed_keys(client)?;
    let missing = &HARDWARE_KEY_FAILURES[0];
    fail(client, "fail_next", missing)?;
    client.click("keys-add-hardware-key")?;
    let step = "add a hardware key";
    if problem_shows(world, client, step, missing.error, missing.title)? {
        let label = client.layout()?.text_in("key-dialog-alternative");
        client.click("key-dialog-alternative")?;
        world.report.check(
            &format!("{step}: \"{label}\" closes the dialog"),
            label == "Close" && !truthy(client.state()?.at("key_dialog")),
            "",
        );
    }
    calm(client);
    open_page(client, "keys")?;
    client.click("keys-add-hardware-key")?;
    let named = client.wait_state("the name of the new hardware key", NETWORK, |state| {
        state.at("key_dialog")["NameHardwareKey"].is_object()
    });
    world.report.add(
        "\"Add a hardware key\" stores the key and asks for its name",
        if named.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the dialog is {}; the authenticator holds {} credential(s)",
            client.state()?.at("key_dialog"),
            credentials(client)?.len()
        ),
        None,
        &client.shot_or_none("name-hardware-key"),
    );
    if named.is_err() {
        calm(client);
        return Ok(None);
    }
    screen::audit_overlay(world, client, "the dialog that names a hardware key")?;
    client.fill("key-name-input", name)?;
    client.click("key-dialog-accept")?;
    let listed = client
        .wait_layout("the named key in the list", NETWORK, |layout| {
            layout.text_in("keys-list").contains(name)
        })
        .is_ok();
    let now = listed_keys(client)?;
    world.report.check(
        "the new hardware key is listed under the name it was given",
        listed && now.len() == at_first.len() + 1,
        format!("the list says: {}", client.layout()?.text_in("keys-list")),
    );
    calm(client);
    Ok(now.into_iter().find(|id| !at_first.contains(id)))
}

/// "Add a passkey": what a passkey is first, "Cancel" of that, then the
/// system. Answers with the id of the row of the new passkey.
fn add_passkey(world: &mut World, client: &Client) -> Res<Option<String>> {
    open_page(client, "keys")?;
    let at_first = listed_keys(client)?;
    client.click("keys-add-passkey")?;
    let intro = client
        .wait_state("the words about a passkey", SOON, |state| {
            state.at("key_dialog") == "PasskeyIntro"
        })
        .is_ok();
    let asked_before = client.keys_state()?["calls_total"].as_u64().unwrap_or(0);
    world.report.check(
        "\"Add a passkey\" says what a passkey is before the system is asked",
        intro && client.layout()?.text_in("key-dialog-title") == "Keep your key in a passkey",
        format!(
            "the dialog says \"{}\"",
            client.layout()?.text_in("key-dialog-title")
        ),
    );
    if !intro {
        calm(client);
        return Ok(None);
    }
    screen::audit_overlay(world, client, "the dialog about a passkey")?;
    client.click("key-dialog-cancel")?;
    world.report.check(
        "\"Cancel\" of the words about a passkey asks the system nothing",
        !truthy(client.state()?.at("key_dialog"))
            && client.keys_state()?["calls_total"].as_u64() == Some(asked_before),
        "",
    );
    client.click("keys-add-passkey")?;
    client.wait_id("key-dialog-accept")?;
    client.click("key-dialog-accept")?;
    let _ = client.wait_state("the passkey to be made", NETWORK, |state| {
        state.system["authenticator"]["calls_total"].as_u64() > Some(asked_before)
            && state.system["authenticator"]["waiting"] == false
    });
    let listed = client
        .wait_layout("the passkey in the list", SOON, |layout| {
            layout.has("key-dialog-problem")
                || layout
                    .with_prefix("key-")
                    .iter()
                    .filter(|node| node.id.as_deref().is_some_and(|id| id.ends_with("-remove")))
                    .count()
                    > at_first.len()
        })
        .is_ok_and(|layout| !layout.has("key-dialog-problem"));
    let dialog = client.state()?.at("key_dialog").clone();
    let linked = dialog["PasskeyLinked"].is_array();
    world.report.add(
        "\"Create passkey\" adds a passkey to the identity and says which parties it is linked to",
        if listed && linked {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the dialog is {dialog}; the list says: {}",
            client.layout()?.text_in("keys-list")
        ),
        None,
        &client.shot_or_none("passkey-added"),
    );
    if linked {
        screen::audit_overlay(world, client, "the dialog of a linked passkey")?;
        client.click_if_there("key-dialog-accept")?;
        world.report.check(
            "\"Done\" closes the dialog of the new passkey",
            !truthy(client.state()?.at("key_dialog")),
            "",
        );
    }
    calm(client);
    open_page(client, "keys")?;
    Ok(listed_keys(client)?
        .into_iter()
        .find(|id| !at_first.contains(id)))
}

/// A key the authenticator already holds for this identity is not added
/// twice: the dialog says so, and "Close" closes it.
fn already_added(world: &World, client: &Client, button: &str, what: &str) -> Res<()> {
    open_page(client, "keys")?;
    let count = listed_keys(client)?.len();
    client.click(button)?;
    if button == "keys-add-passkey" {
        client.wait_id("key-dialog-accept")?;
        client.click("key-dialog-accept")?;
    }
    let step = format!("add {what} a second time");
    if problem_shows(world, client, &step, "exists", "Already one of your keys")? {
        let label = client.layout()?.text_in("key-dialog-alternative");
        client.click("key-dialog-alternative")?;
        world.report.check(
            &format!("{step}: \"{label}\" closes the dialog, and the list is as it was"),
            label == "Close"
                && !truthy(client.state()?.at("key_dialog"))
                && listed_keys(client)?.len() == count,
            "",
        );
    }
    calm(client);
    Ok(())
}

/// A key is removed on the Keys page: a question first, then it leaves
/// the list.
fn remove_key(world: &World, client: &Client, row: &str) -> Res<()> {
    open_page(client, "keys")?;
    let count = listed_keys(client)?.len();
    let button = format!("{row}-remove");
    if !client.layout()?.has(&button) {
        world.report.fail(
            "a key that was added can be removed",
            format!("its row has no #{button}"),
        );
        return Ok(());
    }
    client.click(&button)?;
    let asked = client.shows_shortly("prompt-accept");
    world.report.check(
        "removing a key asks first",
        asked,
        format!("the question: {}", client.layout()?.text_in("prompt-title")),
    );
    if asked {
        client.click("prompt-accept")?;
        let gone = client
            .wait_layout("the key to leave the list", NETWORK, |layout| {
                !layout.has(row)
            })
            .is_ok();
        world.report.check(
            "a removed key leaves the list",
            gone && listed_keys(client)?.len() + 1 == count,
            format!("the list says: {}", client.layout()?.text_in("keys-list")),
        );
    }
    calm(client);
    Ok(())
}

/// The Keys page at first: the one key of the identity, and where it
/// lives.
fn keys_at_first(world: &World, client: &Client, lives: &str) -> Res<()> {
    open_page(client, "keys")?;
    let storage = client.layout()?.text_in("keys-storage");
    let keys = listed_keys(client)?;
    world.report.check(
        "the Keys page lists the key of the identity and says where it lives",
        keys.len() == 1 && storage.to_lowercase().contains(lives),
        format!("{} key(s); the key lives: {storage}", keys.len()),
    );
    Ok(())
}

/// Asks the window of `client` to close, waits for the program to end
/// and starts it again on the same data: the next start of the client.
fn start_again(world: &mut World, client: Arc<Client>) -> Res<Arc<Client>> {
    let name = client.name.clone();
    let clean = client.close()?;
    world.report.check(
        &format!("client {name} ends by itself when its window is asked to close"),
        clean,
        "",
    );
    drop(client);
    world.stop_client(&name);
    world.client(&name)
}

pub fn passkey(world: &mut World) -> Res<()> {
    let (e, fingerprint, words) = first_run_in(
        world,
        &FirstRun {
            name: "e",
            display: "Passkey Pia",
            home: "key-home-passkey",
            what: "in a passkey",
            failures: &PASSKEY_FAILURES,
            waiting_title: "Creating your passkey",
        },
    )?;
    let made = credentials(&e)?;
    keys_at_first(world, &e, "passkey")?;
    recovery_phrase(world, &e, "in a passkey", &words)?;
    if let Some(spare) = add_hardware_key(world, &e, "Spare key")? {
        remove_key(world, &e, &spare)?;
    }
    // The passkey provider of this device has a passkey of the identity.
    already_added(world, &e, "keys-add-passkey", "a passkey")?;

    // The next start: the passkey was asked for once on this device.
    let e = start_again(world, e)?;
    let state = e.state()?;
    let shown = if truthy(state.at("onboarding")) {
        format!("the window shows: {}", e.layout()?.text_in("onboarding"))
    } else {
        format!(
            "Home shows {}",
            e.wait_id("home-fingerprint")?.text_in("home-fingerprint")
        )
    };
    world.report.add(
        "an identity in a passkey asks for nothing at the next start",
        if !truthy(state.at("onboarding")) && bare(&shown).contains(&bare(&fingerprint)) {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        shown,
        None,
        &e.shot_or_none("passkey-next-start"),
    );
    drop(e);
    world.stop_client("e");

    let Some(credential) = made.first() else {
        world.report.fail(
            "a second device restores the identity from its passkey",
            "the authenticator of the first device held no credential to take along",
        );
        return Ok(());
    };
    restore_with_key(
        world,
        "g",
        "its passkey",
        "passkey",
        "No passkey of Parties found",
        credential,
        &fingerprint,
    )
}

pub fn hardware_key(world: &mut World) -> Res<()> {
    let (f, fingerprint, words) = first_run_in(
        world,
        &FirstRun {
            name: "f",
            display: "Yubi Yara",
            home: "key-home-hardware-key",
            what: "on a hardware key",
            failures: &HARDWARE_KEY_FAILURES,
            waiting_title: "Touch your security key",
        },
    )?;
    let made = credentials(&f)?;
    keys_at_first(world, &f, "hardware")?;
    recovery_phrase(world, &f, "on a hardware key", &words)?;
    if let Some(passkey) = add_passkey(world, &f)? {
        remove_key(world, &f, &passkey)?;
    }
    // The key that holds the identity is plugged in: not a second time.
    already_added(world, &f, "keys-add-hardware-key", "the hardware key")?;
    let Some(credential) = made.iter().find(|credential| credential["roaming"] == true) else {
        world.report.fail(
            "the identity on a hardware key made a credential on a key apart from the device",
            format!("the authenticator holds {made:?}"),
        );
        return Ok(());
    };

    // The next start: the key is needed again, and it is not plugged in.
    let f = start_again(world, f)?;
    screen::home_size(&f)?;
    let card = f.wait_layout("the unlock step", NETWORK, |layout| {
        layout.has("restore-accept") && layout.has("onboarding-title")
    });
    let layout = f.layout()?;
    world.report.add(
        "an identity on a hardware key asks for the key at the next start",
        if card.is_ok()
            && layout.text_in("onboarding-title") == "Unlock with your hardware key"
            && layout.text_in("restore-accept").contains("Unlock")
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the window says \"{}\" with the button \"{}\"",
            layout.text_in("onboarding-title"),
            layout.text_in("restore-accept")
        ),
        None,
        &f.shot_or_none("unlock-step"),
    );
    if card.is_err() {
        return Ok(());
    }
    screen::audit_layouts(
        world,
        &f,
        &screen::Screen {
            name: "the unlock step",
            ..screen::Screen::default()
        },
    )?;

    // No key answers; a key with another identity; a wrong PIN; the key.
    let what = "unlock with the hardware key";
    let absent = "No identity on this security key";
    f.click("restore-accept")?;
    if problem_shows(world, &f, what, "no credential", absent)? {
        let label = f.layout()?.text_in("key-dialog-alternative");
        f.click("key-dialog-alternative")?;
        world.report.check(
            &format!("{what}: \"{label}\" closes the dialog, and the step stays"),
            label == "Close"
                && !truthy(f.state()?.at("key_dialog"))
                && f.layout()?.has("restore-accept"),
            "",
        );
    }
    calm(&f);
    let other = json!({
        "id": credential["id"],
        "seed": credential["seed"].as_u64().map_or(1, |seed| (seed + 101) % 256),
        "roaming": true,
    });
    plug_in(&f, &other)?;
    f.click("restore-accept")?;
    if problem_shows(
        world,
        &f,
        what,
        "another identity",
        "That is another identity",
    )? {
        f.click("key-dialog-alternative")?;
    }
    calm(&f);
    plug_in(&f, credential)?;
    let wrong_pin = failure("pin_invalid", "Wrong PIN");
    fail(&f, "fail_next_ask", &wrong_pin)?;
    f.click("restore-accept")?;
    if problem_shows(world, &f, what, wrong_pin.error, wrong_pin.title)? {
        // "Try again", with the PIN right this time.
        f.click("key-dialog-accept")?;
    } else {
        calm(&f);
        f.click("restore-accept")?;
    }
    let unlocked = through_to_home(&f).map(|_| ());
    let shown = f.layout()?.text_in("home-fingerprint");
    world.report.add(
        "the hardware key unlocks the identity",
        if unlocked.is_ok() && bare(&shown) == bare(&fingerprint) {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        match &unlocked {
            Ok(()) => format!("before the restart {fingerprint}, after the unlock {shown}"),
            Err(fault) => fault.to_string(),
        },
        None,
        &f.shot_or_none("unlocked"),
    );
    calm(&f);
    drop(f);
    world.stop_client("f");

    restore_with_key(
        world,
        "h",
        "its hardware key",
        "hardware-key",
        absent,
        credential,
        &fingerprint,
    )
}

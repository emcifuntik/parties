//! The scenarios, and the stages they start from.
//!
//! A scenario is a function over the [`World`]. It gets to the state it
//! needs through a stage of this module ([`identity`], [`owner`],
//! [`members`]): a stage does the least that leads there and does nothing
//! when the world is there already, so a scenario runs alone
//! (`parties-e2e chat`) as well as after the others.
//!
//! To add one: write `fn my_feature(world: &mut World) -> Res<()>` in a
//! file of this folder, take the clients from a stage, act through
//! [`Client`] and say what was checked through `world.report`, then add
//! a line to [`ALL`]. A step that cannot be done returns its fault with
//! `?`: the runner reports it with a picture, the tree and the state of
//! every window, and goes on with the next scenario.

use std::sync::Arc;
use std::time::Duration;

use crate::client::{Client, NETWORK, Res, SOON, State};
use crate::press::truthy;
use crate::report::Outcome;
use crate::screen;
use crate::tree::Layout;
use crate::world::{NAME_A, NAME_B, World, snapshot};

mod chat;
mod closing;
mod first_run;
mod keys;
mod party;
mod party_settings;
mod settings;
mod share;
mod voice;
mod window;

/// A scenario of the runner.
#[derive(Clone, Copy, Debug)]
pub struct Scenario {
    /// What `parties-e2e <filter>` matches.
    pub name: &'static str,
    /// What it covers, for `--list` and the report.
    pub about: &'static str,
    pub run: fn(&mut World) -> Res<()>,
}

/// Every scenario, in the order a full run takes them.
pub const ALL: [Scenario; 20] = [
    Scenario {
        name: "first-run",
        about: "Onboarding on this device: a name, a picture, the three homes of a key, the recovery phrase",
        run: first_run::first_run,
    },
    Scenario {
        name: "restore",
        about: "A second device restores the identity from its recovery phrase, and closes cleanly",
        run: first_run::restore,
    },
    Scenario {
        name: "key-passkey",
        about: "An identity in a passkey: each failure's dialog, Cancel, the Keys page (add, name, remove, the phrase), the next start, restore on a second device",
        run: keys::passkey,
    },
    Scenario {
        name: "key-hardware",
        about: "An identity on a hardware key: each failure's dialog, Cancel, no recovery phrase, the unlock step of the next start, restore on a second device",
        run: keys::hardware_key,
    },
    Scenario {
        name: "home",
        about: "Home: the fingerprint, the join dialog, the + of the title bar",
        run: party::home,
    },
    Scenario {
        name: "join-owner",
        about: "Joining with the first join code makes the owner",
        run: party::join_owner,
    },
    Scenario {
        name: "party-view",
        about: "The party view: channels, rooms, the members panel, names in Cyrillic",
        run: party::party_view,
    },
    Scenario {
        name: "second-member",
        about: "A join code is made and a second member joins with its link",
        run: party::second_member,
    },
    Scenario {
        name: "chat",
        about: "Text chat both ways: send, edit, delete, reply, react, pin, search, mention, paste",
        run: chat::chat,
    },
    Scenario {
        name: "attachments",
        about: "A file is attached, arrives, and is downloaded",
        run: chat::attachments,
    },
    Scenario {
        name: "voice",
        about: "A voice room from two clients: join, mute, deafen, leave, and what the other sees",
        run: voice::voice,
    },
    Scenario {
        name: "share",
        about: "Sharing a screen: the menu, the picker, the stream on both sides, its controls",
        run: share::share,
    },
    Scenario {
        name: "stream-windows",
        about: "A stream on the whole screen and in its own window",
        run: share::stream_windows,
    },
    Scenario {
        name: "camera",
        about: "The camera menu",
        run: share::camera,
    },
    Scenario {
        name: "settings",
        about: "Every page of Settings: each list, switch and button",
        run: settings::settings,
    },
    Scenario {
        name: "keys",
        about: "The Keys page of an identity on this device: the recovery phrase again, the fingerprint",
        run: settings::keys,
    },
    Scenario {
        name: "party-settings",
        about: "Every page of the party's settings: channels, roles, members, codes, bans, audit log",
        run: party_settings::party_settings,
    },
    Scenario {
        name: "leave-party",
        about: "A member leaves the party, and the party forgets them",
        run: party::leave_party,
    },
    Scenario {
        name: "window",
        about: "The window: its smallest size, maximise, minimise, close",
        run: window::window,
    },
    Scenario {
        name: "closing",
        about: "One request to close ends a client in every state: a dialog, a list, a preview, a stream, a share",
        run: closing::closing,
    },
];

/// Runs the scenarios whose name contains one of `filters`, or all of
/// them.
/// Whether a filter of the command line chooses the scenario `name`: the
/// name of a scenario chooses that one alone, any other text every
/// scenario whose name has it.
pub fn chosen(name: &str, filter: &str) -> bool {
    if ALL.iter().any(|scenario| scenario.name == filter) {
        name == filter
    } else {
        name.contains(filter)
    }
}

pub fn run(world: &mut World, filters: &[String]) -> usize {
    let mut ran = 0;
    for scenario in ALL {
        if !filters.is_empty() && !filters.iter().any(|filter| chosen(scenario.name, filter)) {
            continue;
        }
        ran += 1;
        world.report.begin(scenario.name);
        let began = std::time::Instant::now();
        let outcome = (scenario.run)(world);
        crate::timing::scenario(scenario.name, began.elapsed());
        if let Err(fault) = outcome {
            let files = snapshot(world, scenario.name);
            world.report.add(
                "the scenario runs to its end",
                Outcome::Fail,
                format!("stopped: {fault}"),
                None,
                &files,
            );
            // Whatever was open when it stopped must not meet the next
            // scenario.
            for client in world.clients() {
                calm(&client);
            }
        }
        // Nothing of the run may have come where the person at this
        // machine works. Said only when it did.
        for client in world.clients() {
            if let Ok(Some(wrong)) = client.strayed() {
                world.report.fail(
                    &format!(
                        "the window of client {} stays off the main monitor and out of the front",
                        client.name
                    ),
                    wrong,
                );
                let _ = client.go_home();
            }
        }
    }
    ran
}

/// Closes whatever lies over a window and puts the window back to the
/// size it has between audits.
pub fn calm(client: &Client) {
    let _ = screen::dismiss(client, None);
    // What the composer was set to: an edit or a reply that a scenario
    // left behind.
    if let Ok(state) = client.state()
        && (truthy(state.at("chat.editing")) || truthy(state.at("chat.replying")))
    {
        let _ = client.click_if_there("composer-mode-cancel");
    }
    let _ = screen::home_size(client);
}

/// The id of the first party the client is a member of.
#[must_use]
pub fn party_of(state: &State) -> Option<u64> {
    state.at("switcher.parties")[0]["id"].as_u64()
}

/// Whether the window shows a party.
#[must_use]
pub fn in_party_view(state: &State) -> bool {
    state.at("switcher.view")["Party"].is_u64()
}

/// The client `name` with an identity: created on this device, the
/// shortest way, when the client has none.
///
/// # Errors
///
/// When the client does not start or the identity is not made.
pub fn identity(world: &mut World, name: &str, display: &str) -> Res<Arc<Client>> {
    let client = world.client(name)?;
    calm(&client);
    if !truthy(client.state()?.at("onboarding")) {
        return Ok(client);
    }
    client.wait_id("create-name-input")?;
    client.fill("create-name-input", display)?;
    client.click("create-identity")?;
    client.wait_id("backup-written")?;
    if name == "a" {
        world.facts.phrase = phrase_shown(&client.layout()?);
    }
    client.click("backup-written")?;
    client.click("backup-continue")?;
    client.wait_state("the identity to be made", NETWORK, |state| {
        !truthy(state.at("onboarding"))
    })?;
    Ok(client)
}

/// The words of the recovery phrase the backup card shows.
#[must_use]
pub fn phrase_shown(layout: &Layout) -> Vec<String> {
    (1..=24)
        .map_while(|number| {
            let id = format!("phrase-word-{number}");
            layout.has(&id).then(|| {
                // The cell shows its number and the word: the word is
                // the last run of letters.
                layout
                    .text_in(&id)
                    .split_whitespace()
                    .rfind(|part| part.chars().all(char::is_alphabetic))
                    .unwrap_or_default()
                    .to_owned()
            })
        })
        .collect()
}

/// Puts the party in front of the window, out of its settings, with
/// nothing over it.
///
/// # Errors
///
/// When the client is in no party.
pub fn open_party(client: &Client) -> Res<()> {
    calm(client);
    let state = client.state()?;
    let party =
        party_of(&state).ok_or_else(|| format!("[{}] is a member of no party", client.name))?;
    if !in_party_view(&state) {
        client.click(&format!("switch-party-{party}"))?;
        client.wait_state("the party to be in front", SOON, in_party_view)?;
    }
    if truthy(client.state()?.at("party_settings")) {
        client.click("party-settings-back")?;
    }
    client.wait_id("left-panel")?;
    Ok(())
}

/// Opens the text chat of the party: out of a room's stage, on the first
/// text channel.
///
/// # Errors
///
/// When the party has no text channel.
pub fn open_chat(client: &Client) -> Res<()> {
    open_party(client)?;
    let state = client.state()?;
    let channel = state.at("text_channels")[0]["id"]
        .as_u64()
        .ok_or_else(|| format!("[{}] the party has no text channel", client.name))?;
    if state.at("center") != "Chat" || state.at("selected_channel").as_u64() != Some(channel) {
        client.click(&format!("channel-{channel}"))?;
    }
    client.wait_id("composer-input")?;
    Ok(())
}

/// Joins a party through the join dialog of Home, with a code or a link
/// pasted into its field.
///
/// # Errors
///
/// When the dialog does not lead into the party.
pub fn join_with(client: &Client, code: &str) -> Res<()> {
    calm(client);
    if client.state()?.at("switcher.view") != "Home" {
        client.click("switch-home")?;
    }
    client.click("home-join")?;
    client.wait_id("join-code-input")?;
    client.click("join-code-input")?;
    client.paste(code)?;
    finish_join(client)
}

/// Presses the join dialog's button and waits for the party.
///
/// # Errors
///
/// When the party is not reached.
pub fn finish_join(client: &Client) -> Res<()> {
    client.wait_layout("the join dialog to accept the code", NETWORK, |layout| {
        layout
            .by_id("join-continue")
            .is_some_and(|button| !button.has_class("inert"))
    })?;
    client.click("join-continue")?;
    // A key that is new to this client is shown first: it matches the
    // code, which is what the dialog says, so it is accepted.
    let deadline = std::time::Instant::now() + NETWORK;
    loop {
        let state = client.state()?;
        if in_party_view(&state) && party_of(&state).is_some() && !truthy(state.at("join")) {
            return Ok(());
        }
        if truthy(state.at("trust")) && client.layout()?.has("trust-join") {
            client.click("trust-join")?;
        }
        if std::time::Instant::now() >= deadline {
            let said = client.layout()?.text_in("join-dialog");
            return Err(format!(
                "[{}] the join did not lead into the party within {NETWORK:?}; the dialog says: {said}",
                client.name
            )
            .into());
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

/// Client `a` as the owner of the party on the server of this run.
///
/// # Errors
///
/// When the stage cannot be reached.
pub fn owner(world: &mut World) -> Res<Arc<Client>> {
    let code = world.server()?.first_code.clone();
    let a = identity(world, "a", NAME_A)?;
    if party_of(&a.state()?).is_none() {
        join_with(&a, &code)?;
    }
    Ok(a)
}

/// Makes a join code as the owner does, from the party's menu, and
/// answers with its text, taken from the clipboard of the client.
///
/// # Errors
///
/// When the menu does not lead to a code.
pub fn make_code(a: &Client) -> Res<String> {
    open_party(a)?;
    a.click("party-menu")?;
    a.wait_id("party-menu-code")?;
    a.click("party-menu-code")?;
    a.wait_id("prompt-title")?;
    if !a.layout()?.has("prompt-copy-code") {
        a.click("prompt-accept")?;
    }
    a.wait_layout("the new join code", NETWORK, |layout| {
        layout.has("prompt-copy-code")
    })?;
    a.click("prompt-copy-code")?;
    let state = a.wait_state("the code on the clipboard", SOON, |state| {
        state.system["clipboard"]
            .as_str()
            .is_some_and(|text| text.len() >= 12)
    })?;
    let code = state.system["clipboard"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    a.click("prompt-close")?;
    a.wait_gone("prompt-title")?;
    Ok(code)
}

/// Clients `a`, the owner, and `b`, a member of the same party.
///
/// # Errors
///
/// When the stage cannot be reached.
pub fn members(world: &mut World) -> Res<(Arc<Client>, Arc<Client>)> {
    let a = owner(world)?;
    let b = identity(world, "b", NAME_B)?;
    if party_of(&b.state()?).is_none() {
        let code = make_code(&a)?;
        join_with(&b, &code)?;
    }
    open_party(&a)?;
    open_party(&b)?;
    Ok((a, b))
}

/// The most frames a window may have drawn before its recording began
/// for the recording to say how it opened: a way in of the client takes
/// 480 ms at most, some thirty frames.
const OPENING_SEEN_WITHIN: u64 = 30;

/// The part of the window that may differ between the first recorded
/// frame and the settled one: a caret, a dot that says a party answers,
/// a line that arrived. A view that fades or rises in differs in most of
/// the window.
const OPENING_SAME: f64 = 0.02;

/// The window of `client` opened complete: the first frame the runner
/// recorded of it (`Client::start` records before anything else is
/// asked) is the picture it settled on. Judged once for each start of a
/// client; `what` names the window in the report.
pub fn opened_complete(world: &World, client: &Client, what: &str) {
    let step = format!("the first frame of {what} is the settled one");
    let opening = match client.take_opening() {
        None => return,
        Some(Err(fault)) => {
            world.report.skip(
                &step,
                format!("the window could not be recorded as it opened: {fault}"),
            );
            return;
        }
        Some(Ok(opening)) => opening,
    };
    let motion = &opening.motion;
    if opening.drawn_before > OPENING_SEEN_WITHIN {
        world.report.add(
            &step,
            Outcome::Skip,
            format!(
                "the window had drawn {} frames when the runner reached it: a way in would have been over \
                 ({})",
                opening.drawn_before,
                motion.summary()
            ),
            None,
            std::slice::from_ref(&motion.sheet),
        );
        return;
    }
    world.report.add(
        &step,
        if motion.total_pixels < OPENING_SAME {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "{:.2} % of the window differs between the first recorded frame and the last; the window had \
             drawn {} frame(s) when the recording began ({})",
            motion.total_pixels * 100.0,
            opening.drawn_before,
            motion.summary()
        ),
        None,
        std::slice::from_ref(&motion.sheet),
    );
}

/// The id of the message whose text contains `text`, as the window lists
/// it.
#[must_use]
pub fn message_with(layout: &Layout, text: &str) -> Option<String> {
    layout
        .with_prefix("message-text-")
        .into_iter()
        .rev()
        .find(|node| layout.text_of(node).contains(text))
        .and_then(|node| node.id.as_deref())
        .and_then(|id| id.strip_prefix("message-text-"))
        .map(str::to_owned)
}

/// How long the server takes to let a member send again after five
/// messages in a row (`RATE_CHAT_SEND` of `parties-proto`), and a little
/// more.
const SEND_AGAIN_AFTER: Duration = Duration::from_millis(5500);

/// How long a refusal of a sent message takes to show.
const REFUSAL_SHOWS: Duration = Duration::from_millis(400);

/// The "Try again" links of the messages that were not sent, as the
/// window lists them: `message-{id}-retry`.
#[must_use]
pub fn retry_links(layout: &Layout) -> Vec<String> {
    layout
        .with_prefix("message-")
        .into_iter()
        .filter_map(|node| node.id.clone())
        .filter(|id| id.ends_with("-retry"))
        .collect()
}

/// What the line under a message that was not sent says, by its "Try
/// again" link: "Not sent. You are writing too fast. You can write again
/// in 4 s."
#[must_use]
pub fn failure_line(layout: &Layout, retry_link: &str) -> String {
    let line = retry_link
        .strip_suffix("-retry")
        .map_or_else(String::new, |message| format!("{message}-failure"));
    layout.text_in(&line)
}

/// Whether the line of a message that was not sent says why: more than
/// the two words.
#[must_use]
pub fn says_why(line: &str) -> bool {
    line.strip_prefix("Not sent. ")
        .is_some_and(|reason| reason.trim().len() >= 8)
}

/// After a message was sent: a run types faster than the server lets a
/// member send (five messages in five seconds). A message the server did
/// not take says "Not sent" and why, with "Try again" beside it; the run
/// does what a person would, waits and presses it, and says so in the
/// report with the reason it read.
///
/// # Errors
///
/// When the client cannot be driven.
pub fn sent(world: &World, client: &Client) -> Res<()> {
    let Ok(layout) = client.wait_layout("a refusal", REFUSAL_SHOWS, |layout| {
        !retry_links(layout).is_empty()
    }) else {
        return Ok(());
    };
    let Some(link) = retry_links(&layout).into_iter().next() else {
        return Ok(());
    };
    let line = failure_line(&layout, &link);
    world.report.add(
        "a message the server did not take says why",
        if says_why(&line) {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!("under the message: \"{line}\""),
        None,
        &client.shot_or_none("not-sent"),
    );
    std::thread::sleep(SEND_AGAIN_AFTER);
    client.click(&link)?;
    let went = client
        .wait_layout("the message to go", NETWORK, |layout| !layout.has(&link))
        .is_ok();
    world.report.add(
        "a message the server did not take at once goes with \"Try again\"",
        if went { Outcome::Pass } else { Outcome::Fail },
        format!(
            "the sender saw \"{line}\" (the server lets a member send five messages in five seconds), \
             waited and pressed \"Try again\""
        ),
        None,
        &client.shot_or_none("sent-again"),
    );
    Ok(())
}

/// Types `text` into the composer and sends it with Enter.
///
/// # Errors
///
/// When the message does not show in the sender's own list.
pub fn say(world: &World, client: &Client, text: &str) -> Res<String> {
    client.click("composer-input")?;
    client.type_text(text)?;
    client.key("Enter", &[])?;
    let layout =
        client.wait_layout(&format!("the sent message \"{text}\""), NETWORK, |layout| {
            message_with(layout, text).is_some()
        })?;
    sent(world, client)?;
    message_with(&layout, text).ok_or_else(|| "the message went away".into())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_scenarios_have_distinct_names() {
        let mut names: Vec<&str> = ALL.iter().map(|scenario| scenario.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
    }

    #[test]
    fn a_filter_that_names_a_scenario_chooses_it_alone() {
        assert!(chosen("window", "window"));
        assert!(!chosen("stream-windows", "window"));
        // Any other text chooses by what the names contain.
        assert!(chosen("stream-windows", "windows"));
        assert!(chosen("party-settings", "sett"));
        assert!(chosen("settings", "sett"));
        assert!(!chosen("chat", "sett"));
    }

    #[test]
    fn the_phrase_is_read_from_its_cells() {
        let nodes: Vec<serde_json::Value> = ["1 ocean", "2", "3 zebra"]
            .iter()
            .enumerate()
            .map(|(index, text)| {
                json!({"i": index, "p": null, "d": 0, "tag": "Text", "id": format!("phrase-word-{}", index + 1),
                       "text": text, "x": 0, "y": 0, "w": 10, "h": 10})
            })
            .collect();
        let layout = Layout::from_json(
            &json!({"scale_factor": 1.0, "width": 100.0, "height": 100.0, "nodes": nodes}),
        );
        assert_eq!(phrase_shown(&layout), ["ocean", "", "zebra"]);
    }

    #[test]
    fn a_line_of_a_message_that_was_not_sent_says_why_or_not() {
        let layout = Layout::from_json(
            &json!({"scale_factor": 1.0, "width": 100.0, "height": 100.0, "nodes": [
                {"i": 0, "p": null, "d": 0, "tag": "Text", "id": "message-12-failure",
                 "text": "Not sent. You are writing too fast. You can write again in 4 s.",
                 "x": 0, "y": 0, "w": 10, "h": 10},
                {"i": 1, "p": null, "d": 0, "tag": "Row", "id": "message-12-retry", "x": 0, "y": 20, "w": 10, "h": 10},
                {"i": 2, "p": null, "d": 0, "tag": "Text", "id": "message-text-12", "text": "hello", "x": 0, "y": 40, "w": 10, "h": 10}
            ]}),
        );
        assert_eq!(retry_links(&layout), ["message-12-retry"]);
        let line = failure_line(&layout, "message-12-retry");
        assert!(says_why(&line), "{line}");
        assert!(!says_why("Not sent"));
        assert!(!says_why("Not sent. "));
        assert_eq!(failure_line(&layout, "message-13-retry"), "");
    }

    #[test]
    fn the_newest_message_with_a_text_is_found() {
        let layout = Layout::from_json(
            &json!({"scale_factor": 1.0, "width": 100.0, "height": 100.0, "nodes": [
                {"i": 0, "p": null, "d": 0, "tag": "Text", "id": "message-text-7", "text": "hello there", "x": 0, "y": 0, "w": 10, "h": 10},
                {"i": 1, "p": null, "d": 0, "tag": "Text", "id": "message-text-9", "text": "hello again", "x": 0, "y": 20, "w": 10, "h": 10}
            ]}),
        );
        assert_eq!(message_with(&layout, "hello").as_deref(), Some("9"));
        assert_eq!(message_with(&layout, "there").as_deref(), Some("7"));
        assert_eq!(message_with(&layout, "nothing"), None);
    }
}

//! A press, and what it did.
//!
//! Every control of the window is tested the same way: the pointer goes
//! onto it and the window comes to rest, so that the look of a control
//! under the pointer is not taken for an effect; frames are recorded; the
//! control is pressed; the recording ends when the window is at rest
//! again. Then three things say whether the press did anything: the
//! window's state, what the client asked of the system (a file dialog, a
//! copy, a folder), and whether the last frame is another picture than
//! the first. A control for which all three say "nothing" is drawn and
//! dead, which is a failure. The same recording says whether what the
//! press set off was animated.

use std::time::Duration;

use serde_json::Value;

use crate::client::{Area, Client, Res, State};
use crate::motion::Motion;
use crate::tree::Layout;

/// The most frames a press is recorded for.
const FRAMES: u32 = 120;
/// A recording of a press ends when no frame came for this long.
const IDLE: Duration = Duration::from_millis(260);
/// And after this long at the latest.
const LIMIT: Duration = Duration::from_millis(2600);
/// How much longer a press that seemed to do nothing gets to show an
/// effect: an answer of the server.
const SECOND_LOOK: Duration = Duration::from_millis(900);

/// What a press did.
#[derive(Clone, Debug)]
pub struct Pressed {
    pub before: State,
    pub after: State,
    /// The window after the press.
    pub layout: Layout,
    pub motion: Motion,
    /// The fields of the window's state that changed, as paths.
    pub changed: Vec<String>,
    /// Whether the client asked something of the system.
    pub system_changed: bool,
}

impl Pressed {
    /// Whether anything a person or the system could notice happened.
    #[must_use]
    pub fn did_something(&self) -> bool {
        !self.changed.is_empty() || self.system_changed || self.motion.changed_the_picture()
    }

    /// What happened, in a few words.
    #[must_use]
    pub fn effect(&self) -> String {
        let mut parts = Vec::new();
        if !self.changed.is_empty() {
            let mut fields = self.changed.clone();
            fields.truncate(6);
            parts.push(format!("state changed ({})", fields.join(", ")));
        }
        if self.system_changed {
            parts.push("the system was asked".to_owned());
        }
        if self.motion.changed_the_picture() {
            parts.push(format!(
                "{:.2} % of the picture changed",
                self.motion.total_pixels * 100.0
            ));
        }
        if parts.is_empty() {
            "nothing changed: not the state, not the picture, nothing was asked of the system"
                .to_owned()
        } else {
            parts.join("; ")
        }
    }

    /// Whether a field of the state went from nothing to something.
    #[must_use]
    pub fn opened(&self, path: &str) -> bool {
        !truthy(self.before.at(path)) && truthy(self.after.at(path))
    }
}

/// Whether a value of the state says "something is there": not null, not
/// false, not an empty list.
#[must_use]
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Array(items) => !items.is_empty(),
        _ => true,
    }
}

/// The paths of the fields in which two states differ: the top-level
/// field, and one level below it where the field is an object.
#[must_use]
pub fn changed_fields(before: &Value, after: &Value) -> Vec<String> {
    let mut changed = Vec::new();
    let (Some(before), Some(after)) = (before.as_object(), after.as_object()) else {
        if before != after {
            changed.push("state".to_owned());
        }
        return changed;
    };
    for (name, old) in before {
        let new = after.get(name).unwrap_or(&Value::Null);
        if old == new {
            continue;
        }
        match (old.as_object(), new.as_object()) {
            (Some(old), Some(new)) => {
                let inner: Vec<String> = old
                    .iter()
                    .filter(|(field, value)| new.get(*field) != Some(value))
                    .map(|(field, _)| format!("{name}.{field}"))
                    .chain(
                        new.keys()
                            .filter(|field| !old.contains_key(*field))
                            .map(|field| format!("{name}.{field}")),
                    )
                    .collect();
                if inner.is_empty() {
                    changed.push(name.clone());
                } else {
                    changed.extend(inner);
                }
            }
            _ => changed.push(name.clone()),
        }
    }
    for name in after.keys().filter(|name| !before.contains_key(*name)) {
        changed.push(name.clone());
    }
    changed
}

/// The fields of the state that change by themselves, wherever they
/// are: how long the server took to answer is measured again every few
/// seconds. A press that seems to change only these did nothing.
const RESTLESS: [&str; 1] = ["latency_ms"];

/// `value` without its [`RESTLESS`] fields.
fn calm(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(name, _)| !RESTLESS.contains(&name.as_str()))
                .map(|(name, inner)| (name.clone(), calm(inner)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(calm).collect()),
        other => other.clone(),
    }
}

/// What the system part of the state says besides where the window is
/// and whether it is in front, which a press does not change.
fn asked_of_system(system: &Value) -> Value {
    let mut system = system.clone();
    if let Some(map) = system.as_object_mut() {
        map.remove("window");
    }
    system
}

/// How long the notices of a window are waited for to go, before a
/// press is made again without them.
const NOTICES_GO: Duration = Duration::from_secs(8);

/// The ids of the notices that show.
fn notices(state: &Value) -> Vec<u64> {
    state["toasts"]
        .as_array()
        .map(|toasts| {
            toasts
                .iter()
                .filter_map(|toast| toast["id"].as_u64())
                .collect()
        })
        .unwrap_or_default()
}

/// Whether a notice came between two states. Notices go away by
/// themselves: one that went is not the effect of a press.
fn notice_came(before: &Value, after: &Value) -> bool {
    let old = notices(before);
    notices(after).iter().any(|id| !old.contains(id))
}

/// Whether a notice went between two states.
fn notice_went(before: &Value, after: &Value) -> bool {
    let new = notices(after);
    notices(before).iter().any(|id| !new.contains(id))
}

/// One press of the point `at`, recorded.
fn attempt(client: &Client, at: (f32, f32), name: &str, area: &Area) -> Res<Pressed> {
    // Two looks before the press: what differs between them changes by
    // itself and says nothing about the press.
    let earlier = client.state()?;
    let before = client.state()?;
    let calm_before = calm(&before.state);
    let restless = changed_fields(&calm(&earlier.state), &calm_before);
    client.record(area, FRAMES)?;
    client.click_at(at.0, at.1)?;
    let motion = client.sheet(name, IDLE, LIMIT)?;
    let mut after = client.state()?;
    let differs = |after: &State| -> (Vec<String>, bool) {
        let mut changed = changed_fields(&calm_before, &calm(&after.state));
        changed.retain(|field| {
            !restless.contains(field)
                && (field != "toasts" || notice_came(&before.state, &after.state))
        });
        (
            changed,
            asked_of_system(&before.system) != asked_of_system(&after.system),
        )
    };
    let (mut changed, mut system_changed) = differs(&after);
    if changed.is_empty() && !system_changed && !motion.changed_the_picture() {
        std::thread::sleep(SECOND_LOOK);
        after = client.state()?;
        (changed, system_changed) = differs(&after);
    }
    let layout = client.layout()?;
    Ok(Pressed {
        before,
        after,
        layout,
        motion,
        changed,
        system_changed,
    })
}

/// Presses the point `at` of the window and says what it did. `name` is
/// the name of the contact sheet.
///
/// # Errors
///
/// When the client cannot be driven.
pub fn press_at(client: &Client, at: (f32, f32), name: &str, area: &Area) -> Res<Pressed> {
    client.hover_at(at.0, at.1)?;
    client.settle();
    let pressed = attempt(client, at, name, area)?;
    // Only the picture changed, and a notice went away meanwhile: the
    // picture may have changed for that alone. Once no notice shows, the
    // press is made again and that one is judged.
    let only_the_picture = pressed.changed.is_empty() && !pressed.system_changed;
    if only_the_picture
        && pressed.motion.changed_the_picture()
        && notice_went(&pressed.before.state, &pressed.after.state)
    {
        let _ = client.wait_state("the notices to go", NOTICES_GO, |state| {
            notices(&state.state).is_empty()
        });
        let _ = std::fs::remove_file(&pressed.motion.sheet);
        return attempt(client, at, name, area);
    }
    Ok(pressed)
}

/// Presses the element with `id` and says what it did.
///
/// # Errors
///
/// When there is no such element or the client cannot be driven.
pub fn press(client: &Client, id: &str, name: &str, area: &Area) -> Res<Pressed> {
    let node = client.reach(id)?;
    press_at(client, node.rect.center(), name, area)
}

/// Presses a key and records what the window does: for what a key
/// closes.
///
/// # Errors
///
/// When the client cannot be driven.
pub fn key_recorded(client: &Client, key: &str, name: &str) -> Res<(State, Motion)> {
    client.settle();
    client.record(&Area::Window, FRAMES)?;
    client.key(key, &[])?;
    let motion = client.sheet(name, IDLE, LIMIT)?;
    Ok((client.state()?, motion))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_fields_that_differ_are_named_one_level_deep() {
        let before =
            json!({"light": false, "join": null, "me": {"muted": false, "room": 4}, "toasts": []});
        let after = json!({"light": false, "join": {"code": ""}, "me": {"muted": true, "room": 4}, "toasts": []});
        assert_eq!(changed_fields(&before, &after), ["join", "me.muted"]);
        assert_eq!(changed_fields(&before, &before), Vec::<String>::new());
        let grown = json!({"light": false, "join": null, "me": {"muted": false, "room": 4, "deafened": true}, "toasts": [], "new": 1});
        assert_eq!(changed_fields(&before, &grown), ["me.deafened", "new"]);
    }

    #[test]
    fn nothing_false_and_empty_are_not_there() {
        for value in [json!(null), json!(false), json!([])] {
            assert!(!truthy(&value), "{value}");
        }
        for value in [
            json!(true),
            json!("Profile"),
            json!({"a": 1}),
            json!([1]),
            json!(0),
        ] {
            assert!(truthy(&value), "{value}");
        }
    }

    #[test]
    fn what_changes_by_itself_is_not_the_effect_of_a_press() {
        let before = json!({
            "me": {"latency_ms": 1, "muted": false},
            "home": {"parties": [{"id": 1, "link": {"latency_ms": 0, "online": 2}}]},
        });
        let later = json!({
            "me": {"latency_ms": 3, "muted": false},
            "home": {"parties": [{"id": 1, "link": {"latency_ms": 2, "online": 2}}]},
        });
        assert_eq!(
            changed_fields(&calm(&before), &calm(&later)),
            Vec::<String>::new()
        );
        let muted = json!({
            "me": {"latency_ms": 3, "muted": true},
            "home": {"parties": [{"id": 1, "link": {"latency_ms": 2, "online": 1}}]},
        });
        assert_eq!(
            changed_fields(&calm(&before), &calm(&muted)),
            ["home.parties", "me.muted"]
        );
    }

    #[test]
    fn a_notice_that_went_is_not_one_that_came() {
        let two = json!({"toasts": [{"id": 4, "text": "Copied"}, {"id": 5, "text": "Saved"}]});
        let one = json!({"toasts": [{"id": 5, "text": "Saved"}]});
        let other = json!({"toasts": [{"id": 5, "text": "Saved"}, {"id": 6, "text": "Copied"}]});
        assert!(notice_went(&two, &one));
        assert!(!notice_came(&two, &one));
        assert!(notice_came(&one, &other));
        assert!(!notice_went(&one, &other));
        assert!(!notice_came(&json!({}), &json!({})));
    }

    #[test]
    fn where_the_window_is_does_not_count_as_asking_the_system() {
        let a = json!({"clipboard": null, "window": {"in_front": false, "place": [1, 2]}});
        let b = json!({"clipboard": null, "window": {"in_front": false, "place": [5, 6]}});
        assert_eq!(asked_of_system(&a), asked_of_system(&b));
        let c = json!({"clipboard": "text", "window": {"in_front": false}});
        assert_ne!(asked_of_system(&a), asked_of_system(&c));
    }
}

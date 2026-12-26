//! `app_state`: the state of the window as JSON.

use lurq::mcp::McpTool;
use serde_json::{Value, json};

use super::{HostState, SCOPE, debug_json};
use crate::ShellModel;
use crate::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

/// FNV-1a: the same for the same text on every run.
pub(super) fn hash(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

pub(super) fn tool(model: ShellModel, host: Option<HostState>) -> McpTool {
    McpTool::new("app_state")
        .description(
            "The state of the window as JSON: every field of the view model (the view, \
             the open dialog, menu and list, the party, its rooms and channels, the chat, \
             the user's voice state, shares, notices, settings), read from its Debug \
             text: a struct is an object with `_type`, a unit variant its name, \
             `Variant(x)` is {\"Variant\": x}, an id its number, None is null. `fields` \
             keeps only those top-level fields. What is secret in it (a recovery \
             phrase, a join code) is {\"_type\": \"Secret\"} and nothing else, and of a \
             PIN it holds only whether one is typed. \
             `hash` changes whenever any other field does. \
             `system` is what the platform shell adds, and is not hidden: its \
             `clipboard` holds what was copied last, whole, also a join code or a \
             recovery phrase after \"Copy\". `window` holds the smallest size \
             the window takes, in screenshot pixels, whether it is idle (nothing to \
             draw, no animation running), which of the two keeps it from being idle \
             (`needs_redraw`, `animating`), `cursor`, the pointer it asks for where the \
             pointer is (`None` hides it), and `frames`, the count of the frames it \
             drew so far: two readings of it say how many frames a second the window \
             draws. A test that waits for the window to come to rest asks for no \
             field (`fields: []`) and reads `window.idle`: unlike lurq_wait, that \
             answers at once, also for a window that shows a live picture and never \
             rests.",
        )
        .scope(SCOPE)
        .read_only()
        .input_schema(json!({
            "type": "object",
            "properties": {
                "fields": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Top-level fields of the state to return; all when absent"
                }
            }
        }))
        .handler(move |ctx, args| {
            let text = format!("{:?}", model.snapshot());
            let mut state = debug_json::debug_to_json(&text);
            if let (Some(fields), Value::Object(map)) =
                (args.get("fields").and_then(Value::as_array), &mut state)
            {
                let keep: Vec<&str> = fields.iter().filter_map(Value::as_str).collect();
                map.retain(|name, _| keep.contains(&name.as_str()));
            }
            let scale = ctx.tree.scale_factor();
            Ok(json!({
                "hash": hash(&text),
                "state": state,
                "system": host.as_ref().map(|host| host()),
                "window": {
                    "scale_factor": scale,
                    "min_width": (WINDOW_MIN_WIDTH as f32 * scale).round(),
                    "min_height": (WINDOW_MIN_HEIGHT as f32 * scale).round(),
                    "idle": !ctx.tree.needs_redraw() && !ctx.tree.has_active_timeline(),
                    "needs_redraw": ctx.tree.needs_redraw(),
                    "animating": ctx.tree.has_active_timeline(),
                    "cursor": format!("{:?}", ctx.tree.cursor()),
                    "frames": ctx.tree.frame_count(),
                },
            }))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, FIXTURE_JOIN_CODE, FIXTURE_PHRASE, Pictures};
    use crate::model::{KeyDialog, Secret};

    #[test]
    fn a_secret_is_there_and_not_said() {
        let mut state = fixtures::glass_join(&Pictures::none());
        let words = FIXTURE_PHRASE.map(str::to_owned).to_vec();
        state.key_dialog = Some(KeyDialog::RecoveryPhrase(Secret::new(words)));
        let text = format!("{:?}", ShellModel::new(state).snapshot());
        assert!(!text.contains(FIXTURE_JOIN_CODE) && !text.contains(&FIXTURE_PHRASE.join(" ")));
        let state = debug_json::debug_to_json(&text);
        let hidden = json!({"_type": "Secret", "_more": true});
        assert_eq!(state["join"]["code"], hidden);
        assert_eq!(state["key_dialog"], json!({"RecoveryPhrase": hidden}));
    }

    #[test]
    fn the_hash_of_a_text_is_the_same_on_every_run() {
        assert_eq!(hash(""), "cbf29ce484222325");
        assert_eq!(hash("a"), "af63dc4c8601ec8c");
        assert_ne!(hash("ShellState { a: 1 }"), hash("ShellState { a: 2 }"));
    }
}

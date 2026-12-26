//! The task that reads the engine.

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::sync::Arc;

use parties_core::StateReader;
use parties_ui::live::effect::ChatKey;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::facts::{self, Facts, Happening};

/// Follows the engine: the facts of every session, and what changed.
///
/// `looked_at` says which chat the user looks at, if any, whenever the
/// engine is read: a mention there is no news.
///
/// `happened` is told after every change of the engine's state, also when
/// nothing a shell cares about came of it: the list is empty then. It ends
/// the task with [`ControlFlow::Break`]. Both run on a worker of the runtime
/// and must not block.
pub async fn follow(
    mut state: StateReader,
    looked_at: impl Fn() -> Option<ChatKey>,
    mut happened: impl FnMut(&[Happening]) -> ControlFlow<()>,
) {
    let changed = Arc::new(Notify::new());
    // One small task per session wakes this one when the session's state
    // changed. The engine holds at most `parties_core::limits::MAX_SESSIONS`.
    let mut watchers: BTreeMap<u32, JoinHandle<()>> = BTreeMap::new();
    let mut before = Facts::new();
    loop {
        let engine = state.engine();
        watchers.retain(|id, watcher| {
            let alive = engine
                .sessions
                .iter()
                .any(|session| session.id.get() == *id);
            if !alive {
                watcher.abort();
            }
            alive
        });
        let looked_at = looked_at();
        let mut facts = Facts::new();
        for session in &engine.sessions {
            let Some(mut reader) = state.session(session.id) else {
                continue;
            };
            let looked_at = looked_at
                .filter(|chat| chat.session.0 == session.id.get())
                .map(|chat| chat.channel);
            let known = facts::of_session(&reader.snapshot(), looked_at);
            facts.insert(session.id.get(), known);
            watchers.entry(session.id.get()).or_insert_with(|| {
                let changed = Arc::clone(&changed);
                tokio::spawn(async move {
                    while reader.changed().await.is_some() {
                        changed.notify_one();
                    }
                    // The session ended: its last state is looked at once.
                    changed.notify_one();
                })
            });
        }
        let happenings = facts::changes(&before, &facts);
        before = facts;
        if happened(&happenings).is_break() {
            break;
        }
        tokio::select! {
            _ = state.engine_changed() => {}
            () = changed.notified() => {}
        }
    }
    for watcher in watchers.into_values() {
        watcher.abort();
    }
}

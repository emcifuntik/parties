//! The user is out of a voice room without having asked for it here.

use parties_core::{LeaveCause, ShareKind as VideoKind};
use parties_proto::v2::ChannelKind;

use crate::live::source::{SessionKey, Sources};
use crate::live::text;
use crate::live::view::ViewState;
use crate::model::ToastKind;

/// Says why, and does for a move by somebody else what going to the new
/// room by oneself does ([`rooms::join`](super::super::rooms::join)): a share
/// dialog and a camera menu asked for the room that was left. The microphone
/// and the streams follow the session, and the middle of the window shows
/// the room the user is in. `to` is the room a move took them to.
pub(super) fn left_room(
    view: &mut ViewState,
    sources: &Sources,
    (session, to): (SessionKey, Option<u64>),
    (cause, room, shares): (LeaveCause, &str, &[VideoKind]),
    now_ms: i64,
) {
    let moved = cause == LeaveCause::Moved;
    if moved {
        view.share = None;
        view.camera = None;
    }
    let to = to.and_then(|to| {
        let session = sources.sessions.iter().find(|s| s.key == session)?;
        Some(session.data.channel(to, ChannelKind::Voice)?.name.as_str())
    });
    let Some(said) = text::left_room_text(cause, room, to, shares) else {
        return;
    };
    // Nothing failed when somebody was moved, unless a share ended with it.
    if moved && shares.is_empty() {
        view.toast(ToastKind::Moved, said, now_ms);
    } else {
        view.failed(said, now_ms);
    }
}

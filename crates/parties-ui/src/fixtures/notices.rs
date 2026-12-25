//! What the window says without being asked.

use super::{Pictures, glass_shell};
use crate::{
    model::{Avatar, Reconnecting, ShellState, Toast, ToastKind},
    msg,
};

/// What the window says without being asked, as the sheet of system states
/// of the Glass design draws it: the banner of a reconnect and the three
/// kinds of short notice.
pub fn glass_notices(pictures: &Pictures) -> ShellState {
    let mut state = glass_shell(pictures);
    state.reconnecting = Some(Reconnecting {
        party: "Night Shift".to_owned(),
        attempt: 2,
        next_try: msg::in_seconds(4),
        rejoin: Some("General".to_owned()),
    });
    let toast = |id, kind, text: &str| Toast {
        id,
        kind,
        text: text.to_owned(),
    };
    state.toasts = vec![
        toast(1, ToastKind::Done, msg::copied_join_code()),
        toast(
            2,
            ToastKind::Member(Avatar::monogram("Nadia")),
            "Nadia joined with your join code",
        ),
        toast(3, ToastKind::Failed, "Could not reach night.example.org"),
    ];
    state
}

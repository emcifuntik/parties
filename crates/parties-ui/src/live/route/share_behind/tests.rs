//! The notice that a share falls behind: once each time the engine asks
//! for it.

use parties_core::{KeepingUp, Share, ShareKind as VideoKind};

use super::super::super::testing::{NOW, data, in_lobby, one_party};
use super::super::sessions_changed;
use super::*;
use crate::components::notices::{LINE_CHARS, MAX_LINES};
use crate::model::ToastKind;

/// One party, where the user shares their screen.
fn sharing(keeping_up: KeepingUp) -> Sources {
    let mut sources = one_party();
    let party = data(&mut sources);
    in_lobby(party, vec![(VideoKind::Screen, 7)], Vec::new());
    let share = Share::clone(party.shares.get(VideoKind::Screen).expect("the share"));
    party.shares = [(
        VideoKind::Screen,
        Share {
            keeping_up,
            ..share
        },
    )]
    .into_iter()
    .collect();
    sources
}

#[test]
fn a_share_that_falls_behind_is_told_once_each_time_the_engine_asks() {
    let state = |behind, notices| sharing(KeepingUp { behind, notices });
    let well = state(false, 0);
    let mut view = ViewState::new(true, "Mila");
    let mut told = |before: &Sources, after: &Sources| {
        view.toasts.clear();
        assert!(sessions_changed(&mut view, &before.sessions, after, NOW).is_empty());
        view.toasts
            .iter()
            .map(|entry| (entry.toast.text.clone(), entry.toast.kind.clone()))
            .collect::<Vec<_>>()
    };
    let notice = [(msg::share_behind().to_owned(), ToastKind::Failed)];
    assert_eq!(told(&well, &well), []);
    assert_eq!(told(&well, &state(true, 1)), notice);
    // While it lasts, when it ends, and when it begins again too soon.
    assert_eq!(told(&state(true, 1), &state(true, 1)), []);
    assert_eq!(told(&state(true, 1), &state(false, 1)), []);
    assert_eq!(told(&state(false, 1), &state(true, 1)), []);
    // Ten minutes later the engine asks again.
    assert_eq!(told(&state(false, 1), &state(true, 2)), notice);
    // A new share starts to count anew.
    assert_eq!(told(&state(false, 2), &well), []);
    assert_eq!(told(&well, &state(true, 1)), notice);
}

#[test]
fn the_notice_fits_its_lines() {
    let mut lines: u32 = 1;
    let mut used = 0;
    for word in msg::share_behind().split(' ') {
        let width = word.chars().count();
        if used > 0 && used + 1 + width > LINE_CHARS {
            lines += 1;
            used = width;
        } else {
            used += width + usize::from(used > 0);
        }
    }
    assert!(lines <= MAX_LINES, "{lines} lines");
}

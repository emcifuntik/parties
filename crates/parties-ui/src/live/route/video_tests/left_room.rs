//! The user is out of a voice room without having asked for it here.

use super::*;
use crate::live::view::CameraPick;
use crate::model::CenterView;

#[test]
fn a_leave_the_user_did_not_make_here_says_who_made_it() {
    // In the Lobby now, after a move.
    let sources = room(Vec::new(), Vec::new());
    let left = |cause, to, shares: &[VideoKind]| {
        let mut view = on_party();
        settle(
            &mut view,
            &sources,
            Outcome::LeftRoom {
                session: SESSION,
                room: "Stage".to_owned(),
                to,
                cause,
                shares: shares.to_vec(),
            },
            NOW,
        );
        assert!(view.toasts.len() <= 1);
        view.toasts
            .first()
            .map(|entry| {
                // Nothing failed when somebody else moved the user, unless
                // a share of theirs ended with it.
                let quiet = cause == LeaveCause::Moved && shares.is_empty();
                let expected = if quiet {
                    ToastKind::Moved
                } else {
                    ToastKind::Failed
                };
                assert_eq!(entry.toast.kind, expected, "{cause:?}");
                entry.toast.text.clone()
            })
            .unwrap_or_default()
    };
    assert_eq!(
        left(LeaveCause::Moved, Some(LOBBY), &[VideoKind::Screen]),
        "You were moved to Lobby. Your screen share ended."
    );
    assert_eq!(
        left(LeaveCause::Moved, Some(999), &[]),
        "You were moved to another room."
    );
    assert_eq!(
        left(LeaveCause::Removed, None, &[]),
        "You were taken out of Stage."
    );
    assert_eq!(
        left(
            LeaveCause::Deleted,
            None,
            &[VideoKind::Screen, VideoKind::Camera]
        ),
        "Stage was deleted. Your screen share ended. Your camera was turned off."
    );
    assert_eq!(
        left(LeaveCause::OtherParty, None, &[VideoKind::Camera]),
        "Your camera was turned off. You joined a room in another party."
    );
    // The user's own leave is no news, and neither is a room of another
    // party that ended nothing.
    assert_eq!(left(LeaveCause::User, None, &[VideoKind::Screen]), "");
    assert_eq!(left(LeaveCause::OtherParty, None, &[]), "");
}

/// Whoever is moved is where they would be had they gone there: what asked
/// for the room they left is closed, and what they look at stays.
#[test]
fn a_move_closes_what_asked_for_the_room_that_was_left() {
    let sources = room(Vec::new(), Vec::new());
    let after = |cause| {
        let mut view = on_party();
        go(&mut view, &sources, Command::ShowRoom);
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Screen),
        );
        assert!(view.share.is_some());
        view.camera = Some(CameraPick::default());
        settle(
            &mut view,
            &sources,
            Outcome::LeftRoom {
                session: SESSION,
                room: "Stage".to_owned(),
                to: Some(LOBBY),
                cause,
                shares: Vec::new(),
            },
            NOW,
        );
        view
    };
    let moved = after(LeaveCause::Moved);
    assert!(moved.share.is_none() && moved.camera.is_none());
    assert_eq!(
        moved.center,
        CenterView::Room,
        "the room on show is the new one"
    );
    let stayed = after(LeaveCause::Removed);
    assert!(stayed.share.is_some() && stayed.camera.is_some());
}

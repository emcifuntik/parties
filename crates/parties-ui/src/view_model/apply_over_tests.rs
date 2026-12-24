//! [`ShellModel::apply_over`]: it writes what [`ShellModel::apply`] writes,
//! and leaves alone what the user did meanwhile.

use super::*;
use crate::fixtures::{
    ATTACHMENT_SCOREBOARD, MESSAGE_SARA, Pictures, glass_crop, glass_home, glass_join,
    glass_party_settings, glass_room, glass_settings, glass_shell, glass_welcome,
};

/// The state a few commands lead to from `state`.
fn after(state: ShellState, commands: &[Command]) -> ShellState {
    let model = ShellModel::new(state);
    for command in commands {
        model.dispatch(command.clone());
    }
    model.snapshot()
}

/// With a base that differs, `apply_over` writes what `apply` writes:
/// a signal that `apply` learns to write and `apply_over` does not
/// shows here.
#[test]
fn it_writes_what_apply_writes_where_the_base_differs() {
    let pictures = Pictures::none();
    let states = [
        glass_shell(&pictures),
        glass_home(&pictures),
        glass_room(&pictures),
        glass_join(&pictures),
        glass_welcome(&pictures),
        glass_party_settings(&pictures, PartySettingsPage::Roles),
        // The picture being adjusted, at a zoom and a middle of its
        // own.
        glass_crop(&pictures),
        // A list open under its field.
        after(
            glass_settings(&pictures, SettingsPage::VideoAndSharing),
            &[Command::OpenList(ListField::CameraFrameRate)],
        ),
        // The menu of a message, an answer under way and a file
        // attached.
        after(
            glass_shell(&pictures),
            &[
                Command::ReplyTo(MESSAGE_SARA),
                Command::AttachFile,
                Command::OpenMessageMenu(MESSAGE_SARA),
            ],
        ),
        // The viewer of a picture with its menu.
        after(
            glass_shell(&pictures),
            &[
                Command::OpenPicture(ATTACHMENT_SCOREBOARD),
                Command::OpenPictureMenu(ATTACHMENT_SCOREBOARD),
            ],
        ),
        // The search of the chat with a text in its field.
        {
            let model = ShellModel::new(glass_shell(&pictures));
            model.dispatch(Command::ToggleSearch);
            model.chat_search_signal().set("camera".to_owned());
            model.dispatch(Command::RunSearch);
            model.snapshot()
        },
    ];
    // Each of the new slices is in one of the states, so that the
    // comparison below is about it.
    assert!(states.iter().any(|state| state.crop.is_some()));
    assert!(states.iter().any(|state| state.open_list.is_some()));
    assert!(states.iter().any(|state| state.chat.menu.is_some()));
    assert!(states.iter().any(|state| state.chat.replying.is_some()));
    assert!(states.iter().any(|state| state.chat.viewer.is_some()));
    assert!(states.iter().any(|state| state.chat.picture_menu.is_some()));
    assert!(states.iter().any(|state| !state.chat.uploads.is_empty()));
    assert!(
        states
            .iter()
            .any(|state| matches!(&state.chat.drawer, Some(ChatDrawer::Search(search)) if !search.query.is_empty()))
    );
    for (index, from) in states.iter().enumerate() {
        for to in &states {
            let model = ShellModel::new(from.clone());
            let base = model.snapshot();
            model.apply_over(&base, to.clone());
            let over = model.snapshot();
            let plain = ShellModel::new(from.clone());
            plain.apply(to.clone());
            assert_eq!(over, plain.snapshot(), "from state {index}");
        }
    }
}

#[test]
fn what_the_user_typed_after_the_snapshot_is_left_alone() {
    let model = ShellModel::new(glass_shell(&Pictures::none()));
    let base = model.snapshot();
    let mut state = base.clone();
    state.text_channels[0].name = "renamed-by-the-server".to_owned();
    // The user types and closes a menu while the owner works.
    model.draft_signal().set("typed since".to_owned());
    model.member_search_signal().set("jo".to_owned());
    model.sensitivity_signal().set(-12);

    model.apply_over(&base, state);

    let after = model.snapshot();
    assert_eq!(after.text_channels[0].name, "renamed-by-the-server");
    assert_eq!(after.draft, "typed since");
    assert_eq!(after.member_search, "jo");
    assert_eq!(after.voice.sensitivity_db, -12);
}

#[test]
fn what_the_owner_changed_on_purpose_is_written() {
    let model = ShellModel::new(glass_shell(&Pictures::none()));
    model.draft_signal().set("to be sent".to_owned());
    model.party_menu_signal().set(true);
    let base = model.snapshot();
    let mut state = base.clone();
    state.draft.clear();
    state.party_menu_open = false;

    model.apply_over(&base, state);

    let after = model.snapshot();
    assert_eq!(after.draft, "");
    assert!(!after.party_menu_open);
}

#[test]
fn a_popup_the_user_closed_is_not_opened_again() {
    let model = ShellModel::new(glass_shell(&Pictures::none()));
    model.dispatch(Command::TogglePartyMenu);
    let base = model.snapshot();
    assert!(base.party_menu_open);
    // A press outside the menu, after the snapshot.
    model.party_menu_signal().set(false);
    model.apply_over(&base, base.clone());
    assert!(!model.snapshot().party_menu_open);
}

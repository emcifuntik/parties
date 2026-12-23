//! Headless tests of the "Adjust your picture" dialog.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{PartySettingsPage, PictureCrop, SettingsPage, ToastKind, View},
};

/// The dialog over the Profile page, on the sample picture (96 by 64) as
/// it was chosen: whole, around its middle.
fn dialog() -> Harness {
    let mut shell = Harness::settings(SettingsPage::Profile);
    shell.click("profile-change-picture");
    shell
}

fn crop(shell: &Harness) -> PictureCrop {
    shell
        .model
        .snapshot()
        .crop
        .expect("the picture is being adjusted")
}

#[test]
fn the_dialog_has_the_size_of_its_frame() {
    let mut shell = dialog();
    assert_eq!(shell.text("crop-title"), "Adjust your picture");
    let dialog = shell.bounds("picture-crop");
    assert_eq!((dialog.0, dialog.2, dialog.3), (500.0, 440.0, 676.0));
    assert!(close(dialog.1, (900.0 - 676.0) / 2.0 - 20.0));

    // The square the picture lies in, and the round frame in its middle.
    let frame = shell.bounds("crop-frame");
    assert_eq!(frame, (524.0, dialog.1 + 64.0, 392.0, 392.0));
    let circle = shell.bounds("crop-circle");
    assert_eq!(
        circle,
        (frame.0 + 36.0, frame.1 + 36.0, 320.0, 320.0),
        "the round frame"
    );

    // The zoom row: the slider between its two steps, then the reset.
    let (out, slider, zoom_in, reset) = (
        shell.bounds("crop-zoom-out"),
        shell.bounds("crop-zoom"),
        shell.bounds("crop-zoom-in"),
        shell.bounds("crop-reset"),
    );
    assert_eq!(out.0, 524.0);
    assert!(out.0 + out.2 < slider.0 && slider.0 + slider.2 < zoom_in.0);
    assert!(close(reset.0 + reset.2, 916.0));
    assert!(close(reset.1, frame.1 + 392.0 + 16.0));

    // The result at three sizes, standing on one line.
    let previews: Vec<_> = ["72", "40", "24"]
        .into_iter()
        .map(|size| shell.bounds(&format!("crop-preview-{size}")))
        .collect();
    assert_eq!(previews[0].0, 524.0);
    for (preview, size) in previews.iter().zip([72.0, 40.0, 24.0]) {
        assert_eq!((preview.2, preview.3), (size, size));
        assert!(close(preview.1 + preview.3, previews[0].1 + 72.0));
    }

    // The buttons end 24 px above the edge of the dialog.
    let save = shell.bounds("crop-save");
    assert!(close(save.1 + save.3, dialog.1 + dialog.3 - 24.0));
    assert!(close(save.0 + save.2, 916.0));
    assert_eq!(shell.bounds("crop-choose-another").0, 524.0);
}

#[test]
fn the_kept_square_fills_the_round_frame() {
    let mut shell = dialog();
    let chosen = crop(&shell);
    assert_eq!((chosen.width, chosen.height), (96, 64));
    assert_eq!(chosen.zoom, PictureCrop::ZOOM_MIN);

    // 64 pixels of the picture across 320 of the screen: the picture is
    // drawn five times its size, 80 px of it hanging out on each side.
    let circle = shell.bounds("crop-circle");
    let picture = shell.bounds("crop-picture");
    assert!(close(picture.0, circle.0 - 80.0));
    assert!(close(picture.1, circle.1));
    assert!(close(picture.2, 480.0) && close(picture.3, 320.0));

    // Zoomed in twice it is twice as large, around the same middle.
    shell.model.crop_zoom_signal().set(200);
    shell.pass();
    let picture = shell.bounds("crop-picture");
    assert!(close(picture.2, 960.0) && close(picture.3, 640.0));
    assert!(close(picture.0 + picture.2 / 2.0, circle.0 + 160.0));
    assert!(close(picture.1 + picture.3 / 2.0, circle.1 + 160.0));
}

#[test]
fn the_steps_and_the_reset_change_the_zoom() {
    let mut shell = dialog();
    // Nothing adjusted, nothing to take back.
    assert!(shell.has_class("crop-reset", "inert"));
    shell.click("crop-reset");
    assert_eq!(crop(&shell).zoom, 100);

    shell.click("crop-zoom-in");
    shell.click("crop-zoom-in");
    assert_eq!(crop(&shell).zoom, 100 + 2 * PictureCrop::ZOOM_STEP);
    assert!(!shell.has_class("crop-reset", "inert"));
    shell.click("crop-zoom-out");
    assert_eq!(crop(&shell).zoom, 100 + PictureCrop::ZOOM_STEP);

    // The ends of the range hold.
    shell.model.dispatch(Command::NudgeCropZoom(10_000));
    assert_eq!(crop(&shell).zoom, PictureCrop::ZOOM_MAX);
    shell.model.dispatch(Command::NudgeCropZoom(i32::MIN));
    assert_eq!(crop(&shell).zoom, PictureCrop::ZOOM_MIN);

    shell.model.crop_zoom_signal().set(300);
    shell.model.crop_center_signal().set((0.2, 0.2));
    shell.pass();
    shell.click("crop-reset");
    let reset = crop(&shell);
    assert_eq!((reset.zoom, reset.center), (100, (0.5, 0.5)));
    assert!(shell.has_class("crop-reset", "inert"));
}

#[test]
fn dragging_moves_the_picture_under_the_frame() {
    let mut shell = dialog();
    let frame = shell.bounds("crop-frame");
    let (x, y) = (frame.0 + 196.0, frame.1 + 196.0);

    // 40 px to the left, in steps, as a hand does it. The picture follows:
    // the frame keeps a square 8 pixels of the picture further right.
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Left);
    for step in 1..=8 {
        shell.tree.mouse_move(x - 5.0 * step as f32, y);
        shell.pass();
    }
    shell.tree.mouse_up(x - 40.0, y, MouseButton::Left);
    shell.pass();

    let moved = crop(&shell);
    let region = moved.region();
    assert!(
        (region.x - 24.0).abs() < 1.5,
        "the kept square starts at {}, not near 24",
        region.x
    );
    assert!(close(region.y, 0.0), "the short side has no room");
    let circle = shell.bounds("crop-circle");
    let picture = shell.bounds("crop-picture");
    assert!(close(picture.0, circle.0 - region.x * 5.0));

    // A release ends it: moving on moves nothing.
    shell.tree.mouse_move(x - 200.0, y);
    shell.pass();
    assert_eq!(crop(&shell).center, moved.center);

    // The edge of the picture stops a long drag.
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Left);
    for step in 1..=10 {
        shell.tree.mouse_move(x + 60.0 * step as f32, y);
        shell.pass();
    }
    shell.tree.mouse_up(x + 600.0, y, MouseButton::Left);
    shell.pass();
    assert!(close(crop(&shell).region().x, 0.0));
    // The dialog is still there: a drag is not a press on the scrim.
    assert!(shell.exists("picture-crop"));
}

#[test]
fn saving_makes_it_the_users_picture() {
    let mut shell = dialog();
    assert!(shell.model.snapshot().me.avatar.picture.is_none());
    shell.click("crop-save");

    let state = shell.model.snapshot();
    assert_eq!(state.crop, None);
    assert!(!shell.exists("picture-crop"));
    assert_eq!(state.me.avatar.picture, Some(fixtures::sample_picture()));
    assert_eq!(
        state.profile.picture.as_deref(),
        Some("256 \u{d7} 256, PNG")
    );
    let toast = state.toasts.last().expect("a notice of what was done");
    assert_eq!(
        (&toast.kind, toast.text.as_str()),
        (&ToastKind::Done, "Picture saved")
    );
    // The Profile page shows the file, and offers to remove it.
    assert_eq!(shell.text("profile-picture-file"), "256 \u{d7} 256, PNG");
    assert!(shell.exists("profile-remove-picture"));
}

#[test]
fn cancel_and_the_scrim_keep_the_old_picture() {
    let mut shell = dialog();
    let before = shell.model.snapshot();
    shell.click("crop-zoom-in");
    shell.click("crop-cancel");
    let state = shell.model.snapshot();
    assert_eq!(state.crop, None);
    assert_eq!(state.me.avatar, before.me.avatar);
    assert_eq!(state.profile, before.profile);
    assert!(state.toasts.is_empty());

    shell.click("profile-change-picture");
    assert!(shell.exists("picture-crop"));
    shell.tree.mouse_down(200.0, 500.0, MouseButton::Left);
    shell.tree.mouse_up(200.0, 500.0, MouseButton::Left);
    shell.pass();
    assert!(!shell.exists("picture-crop"));
    assert_eq!(shell.model.snapshot().me.avatar, before.me.avatar);
}

#[test]
fn another_picture_starts_whole_again() {
    let mut shell = Harness::with(fixtures::glass_crop(&Pictures::none()));
    let adjusted = crop(&shell);
    assert_eq!(adjusted.zoom, 160);
    assert!(adjusted.adjusted());

    shell.click("crop-choose-another");
    let chosen = crop(&shell);
    assert!(!chosen.adjusted());
    assert_eq!(shell.model.crop_zoom_signal().get_untracked(), 100);
}

#[test]
fn the_presence_menu_opens_the_dialog_too() {
    let mut shell = Harness::new();
    shell.model.dispatch(Command::ChangePicture);
    shell.pass();
    let state = shell.model.snapshot();
    assert_eq!(state.open_menu, None);
    assert!(state.crop.is_some());
    assert!(shell.exists("picture-crop"));
}

/// The picture of a party: "Change" of the Overview page of its settings
/// opens the same dialog, and what it keeps is drawn wherever the party is.
#[test]
fn the_picture_of_a_party_is_changed_and_removed_on_its_overview_page() {
    let mut shell = Harness::party_settings(PartySettingsPage::Overview);
    assert!(shell.exists("party-picture-tile"));
    assert!(!shell.exists("party-picture-shown"));
    assert!(
        !shell.exists("party-remove-picture"),
        "a party without a picture has none to remove"
    );

    shell.click("party-change-picture");
    assert!(shell.exists("picture-crop"));
    assert_eq!(shell.text("crop-title"), "Adjust the party's picture");
    assert!(crop(&shell).for_party);
    // Another picture and a reset are still about the party.
    shell.click("crop-choose-another");
    assert!(crop(&shell).for_party);
    shell.click("crop-zoom-in");
    shell.click("crop-reset");
    assert!(crop(&shell).for_party);
    shell.click("crop-save");

    let state = shell.model.snapshot();
    assert_eq!(state.crop, None);
    assert!(state.me.avatar.picture.is_none(), "not the user's own");
    let picture = state.party.picture.clone().expect("the party has it");
    let party = state.switcher.connected.expect("a party is in view");
    let tab = state
        .switcher
        .parties
        .iter()
        .find(|tab| tab.id == party)
        .expect("its item");
    let card = state
        .home
        .parties
        .iter()
        .find(|card| card.id == party)
        .expect("its card");
    assert_eq!(tab.picture.as_ref(), Some(&picture));
    assert_eq!(card.picture.as_ref(), Some(&picture));
    let toast = state.toasts.last().expect("a notice of what was done");
    assert_eq!(
        (&toast.kind, toast.text.as_str()),
        (&ToastKind::Done, "Party picture saved")
    );
    // The page draws it in its tile, as large as the tile.
    let tile = shell.bounds("party-picture-tile");
    let shown = shell.bounds("party-picture-shown");
    assert!(close(shown.2, tile.2) && close(shown.3, tile.3));
    // On Home the card of the party draws it too.
    shell.model.dispatch(Command::ShowView(View::Home));
    shell.pass();
    assert!(shell.exists(&format!("party-picture-{}", party.0)));

    // "Remove" goes back to the icon, everywhere.
    shell.model.dispatch(Command::ShowView(View::Party(party)));
    shell
        .model
        .dispatch(Command::ShowPartySettings(PartySettingsPage::Overview));
    shell.pass();
    shell.click("party-remove-picture");
    let state = shell.model.snapshot();
    assert_eq!(state.party.picture, None);
    assert!(
        state
            .switcher
            .parties
            .iter()
            .all(|tab| tab.picture.is_none())
    );
    assert!(state.home.parties.iter().all(|card| card.picture.is_none()));
    assert_eq!(
        state.toasts.last().map(|toast| toast.text.as_str()),
        Some("Party picture removed")
    );
    assert!(!shell.exists("party-picture-shown"));
    assert!(!shell.exists("party-remove-picture"));
}

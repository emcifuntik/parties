//! What the platform of a phone may lack: a way to choose a file is offered
//! only where there is one. And the reason why a party makes no join code,
//! which is read over whatever sheet is there.

mod common;

use common::{
    entrance,
    looks::{SIZES, cut, look, safe_area},
    own,
    phone::Phone,
    phone_chat,
};
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{ShellState, Toast, ToastKind},
    view_model::Abilities,
};

/// Every id that leads to the choice of a file.
const CHOOSE: [&str; 4] = [
    "phone-attach",
    "phone-choose-picture",
    "phone-picture-another",
    "phone-change-picture",
];

/// `error-no-join-codes`. The answer of the server that leads to it is in a
/// test of `live/route`.
const NO_CODES: &str = "This party cannot make join codes yet: its host has not set the public \
    address that a join code holds (`address` under `[public]` in server.toml).";

/// A phone whose platform is `able` before anything is drawn of `state`.
fn phone(state: ShellState, picks_files: bool) -> Phone {
    let mut phone = Phone::new(fixtures::glass_home(&Pictures::none()));
    phone.window.model.set_abilities(Abilities {
        picks_files,
        ..Abilities::ALL
    });
    phone.change(|shown| *shown = state);
    phone.sent();
    phone
}

#[test]
fn a_file_is_chosen_only_where_the_platform_can() {
    type Page = (&'static str, fn() -> ShellState, fn(&mut Phone), Command);
    let pages: [Page; 4] = [
        (
            "phone-attach",
            || phone_chat::messages(1, 3),
            phone_chat::enter,
            Command::AttachFile,
        ),
        (
            "phone-choose-picture",
            || entrance::first_start("Mila"),
            |_| {},
            Command::ChangePicture,
        ),
        (
            "phone-picture-another",
            entrance::picture,
            |_| {},
            Command::ChooseAnotherPicture,
        ),
        (
            "phone-change-picture",
            own::me,
            |phone| {
                phone.press("phone-tab-you");
                own::go_to(phone, "name");
            },
            Command::ChangePicture,
        ),
    ];
    for (id, state, go, command) in pages {
        let mut can = phone(state(), true);
        go(&mut can);
        can.sent();
        can.press(id);
        assert_eq!(can.sent().first(), Some(&command), "{id}");

        let mut cannot = phone(state(), false);
        go(&mut cannot);
        for id in CHOOSE {
            assert!(!cannot.exists(id), "{id}");
        }
        look(&mut cannot, id, false);
    }
}

/// The rest of those pages does what it did.
#[test]
fn without_files_a_message_is_written_and_a_name_given() {
    let mut shown = phone(phone_chat::messages(1, 3), false);
    phone_chat::enter(&mut shown);
    let field = shown.bounds("phone-composer-input");
    let place = shown.bounds("phone-composer");
    assert!(field.0 - place.0 <= 16.0, "it begins where the button was");
    shown.press("phone-composer-input");
    assert_eq!(
        shown.window.focused().as_deref(),
        Some("phone-composer-input")
    );

    let mut shown = phone(entrance::first_start("Mila"), false);
    assert!(shown.exists("phone-name"));
    shown.press("phone-name-continue");
    assert!(!shown.sent().is_empty());

    let mut shown = phone(entrance::picture(), false);
    shown.press("phone-picture-save");
    assert_eq!(shown.sent(), [Command::SaveCrop]);
}

// --- No join codes ---

/// As `live/route` leaves it: the sheet has closed, and there is the notice.
fn refuse(state: &mut ShellState) {
    state.prompt = None;
    state.toasts = vec![Toast {
        id: 1,
        kind: ToastKind::Failed,
        text: NO_CODES.to_owned(),
    }];
}

fn is_over_everything(phone: &mut Phone) {
    let (x, y, width, height) = phone.bounds("phone-notice-1");
    phone.sent();
    phone.tap((x + width / 2.0, y + height / 2.0));
    assert_eq!(phone.sent(), [Command::DismissToast(1)]);
}

#[test]
fn why_a_party_makes_no_code_can_be_read() {
    for size in SIZES {
        for is_wide in [false, true] {
            let mut phone = Phone::sized(
                fixtures::glass_shell(&Pictures::none()),
                size,
                safe_area(size),
            );
            if is_wide {
                phone.wider_texts();
            }
            phone.press("phone-party-more");
            phone.tap_in_sheet("phone-party-menu-code");
            assert!(phone.exists("phone-code-draft"));
            phone.change(refuse);
            assert!(!phone.exists("sheet"));
            // Whole, and there when the sheet is gone.
            assert_eq!(cut(&phone), [] as [String; 0], "{size:?}, {is_wide}");
            look(&mut phone, "the reason", is_wide);
            let (_, y, _, height) = phone.bounds("phone-notice-1");
            assert!(y + height < size.1 as f32, "{size:?}");
            is_over_everything(&mut phone);
        }
    }
}

/// Somebody who asks again has the sheet open while the answer comes.
#[test]
fn the_reason_lies_over_a_sheet_and_stays_when_it_goes() {
    let mut phone = Phone::sized(
        fixtures::glass_shell(&Pictures::none()),
        (360, 640),
        safe_area((360, 640)),
    );
    phone.change(refuse);
    phone.press("phone-tab-parties");
    phone.change(|state| state.party_menu_open = true);
    assert!(phone.exists("sheet"));
    assert!(phone.exists("phone-notice-1"));
    phone.back();
    assert!(!phone.exists("sheet"));
    assert!(phone.exists("phone-notice-1"));
    phone.change(|state| state.party_menu_open = true);
    is_over_everything(&mut phone);
    assert!(phone.exists("sheet"), "only the notice was pressed");
}

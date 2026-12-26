//! The menu of the party in front on the phone, and the join code that is
//! made from it.

mod common;

use common::{
    looks::texts,
    phone::{KEYBOARD, Phone, SAFE, SIZE},
};
use lurq::{app::window::SafeAreaInsets, layout::quad::Quad};
use parties_proto::limits::MAX_LABEL_CHARS;
use parties_ui::{
    Command,
    commands::AdminCommand,
    fixtures::{self, NIGHT_SHIFT, Pictures},
    model::{
        ListField, NewJoinCode, Prompt, Reconnecting, Role, RoleId, RoleKind, ShellState, Toast,
    },
    theme::tokens::RADIUS_CONTROL,
    view_model::Abilities,
};

const MORE: &str = "phone-party-more";

/// The party in front, of which the user is no owner.
fn party() -> ShellState {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.party.owned = false;
    state
}

/// The sheet that asks about a new code.
fn draft() -> Phone {
    let mut phone = Phone::new(party());
    phone.press(MORE);
    phone.tap_in_sheet("phone-party-menu-code");
    phone.sent();
    assert!(phone.exists("phone-code-draft"));
    phone
}

fn made(phone: &mut Phone) -> NewJoinCode {
    phone.tap_in_sheet("phone-code-make");
    assert_eq!(phone.sent(), [Command::AcceptPrompt]);
    match phone.window.model.prompt() {
        Some(Prompt::JoinCode(code)) if code.is_made() => code,
        other => panic!("no code was made: {other:?}"),
    }
}

fn lose(phone: &mut Phone) {
    phone.change(|state| {
        state.reconnecting = Some(Reconnecting {
            party_id: Some(NIGHT_SHIFT),
            party: "Night Shift".to_owned(),
            attempt: 1,
            next_try: String::new(),
            rejoin: None,
        });
    });
}

// --- The menu ---

#[test]
fn the_menu_has_what_the_user_may_do_and_the_device_can() {
    let mut phone = Phone::new(party());
    let mut rows = |creates: bool, copies: bool, owned: bool| {
        phone.window.model.set_abilities(Abilities {
            copies_texts: copies,
            ..Abilities::ALL
        });
        phone.change(|state| {
            state.party.access.create_codes = creates;
            state.party.owned = owned;
        });
        if !phone.exists(MORE) {
            return None;
        }
        phone.press(MORE);
        assert!(phone.exists("phone-party-menu"));
        let rows = ["code", "address", "leave"]
            .map(|row| phone.exists(&format!("phone-party-menu-{row}")));
        assert!(phone.back());
        assert!(!phone.exists("phone-party-menu"));
        Some(rows)
    };
    assert_eq!(rows(true, true, false), Some([true, true, true]));
    assert_eq!(rows(false, true, false), Some([false, true, true]));
    assert_eq!(rows(true, true, true), Some([true, true, false]));
    // A code that cannot be handed on is of no use.
    assert_eq!(rows(true, false, false), Some([false, false, true]));
    assert_eq!(rows(true, false, true), None);
}

#[test]
fn only_the_page_of_a_party_has_the_menu() {
    let mut phone = Phone::new(party());
    assert!(phone.exists(MORE));
    phone.press("phone-open-members");
    assert!(!phone.exists(MORE));
    phone.press("phone-tab-room");
    assert!(!phone.exists(MORE));
}

#[test]
fn the_rows_of_the_menu_close_it_and_do_what_they_say() {
    for (row, command) in [
        ("code", Command::CreatePartyJoinCode),
        ("address", Command::Admin(AdminCommand::CopyPartyAddress)),
        ("leave", Command::AskLeaveParty),
    ] {
        let mut phone = Phone::new(party());
        phone.press(MORE);
        assert_eq!(phone.sent(), [Command::TogglePartyMenu]);
        phone.tap_in_sheet(&format!("phone-party-menu-{row}"));
        assert_eq!(phone.sent(), [Command::CloseMenus, command]);
        assert!(!phone.exists("phone-party-menu"), "{row}");
    }
}

#[test]
fn a_menu_that_is_put_away_closes_in_the_state() {
    for with_motion in [false, true] {
        let mut phone = Phone::new(party());
        if with_motion {
            phone.with_motion();
        }
        phone.press(MORE);
        phone.tap((SIZE.0 as f32 / 2.0, 100.0));
        assert!(!phone.exists("phone-party-menu"), "{with_motion}");
        assert!(!phone.window.model.snapshot().party_menu_open);
        // It can be opened again.
        phone.press(MORE);
        assert!(phone.exists("phone-party-menu"), "{with_motion}");
    }
}

#[test]
fn who_left_a_party_is_back_at_the_list() {
    let mut phone = Phone::new(party());
    phone.press(MORE);
    phone.tap_in_sheet("phone-party-menu-leave");
    assert!(phone.exists("phone-question") && phone.exists("phone-party"));
    phone.tap_in_sheet("phone-question-accept");
    assert!(phone.exists("phone-parties") && !phone.exists("phone-party"));
    assert!(!phone.exists("phone-party-1"));
}

#[test]
fn no_code_is_made_while_the_party_is_lost() {
    let mut phone = Phone::new(party());
    lose(&mut phone);
    phone.press(MORE);
    phone.sent();
    phone.tap_in_sheet("phone-party-menu-code");
    assert_eq!(phone.sent(), []);

    let mut phone = draft();
    lose(&mut phone);
    phone.tap_in_sheet("phone-code-make");
    assert_eq!(phone.sent(), []);
    phone.tap_in_sheet("phone-code-cancel");
    assert_eq!(phone.sent(), [Command::CancelPrompt]);
}

#[test]
fn a_menu_without_rows_is_closed_in_the_state_too() {
    let nothing_to_do = |state: &mut ShellState| {
        state.party.access.create_codes = false;
        state.party.owned = true;
    };
    let mut phone = Phone::new(party());
    phone.window.model.set_abilities(Abilities {
        copies_texts: false,
        ..Abilities::ALL
    });
    phone.settle();
    phone.press(MORE);
    assert!(phone.exists("phone-party-menu"));
    phone.change(nothing_to_do);
    assert!(!phone.exists("phone-party-menu"));
    assert!(!phone.window.model.snapshot().party_menu_open);
    phone.change(|state| state.party.owned = false);
    assert!(!phone.exists("phone-party-menu"), "it came up by itself");
    // The next step back is one that is seen.
    assert!(phone.back());
    assert!(phone.exists("phone-parties"));

    // So is the sheet of a party that is no longer in the list.
    phone.long_press("phone-party-3");
    assert!(phone.exists("phone-listed-party"));
    phone.change(|state| state.home.parties.retain(|party| party.id.0 != 3));
    assert!(!phone.exists("phone-listed-party"));
    assert_eq!(phone.window.model.snapshot().home_menu, None);
}

#[test]
fn back_answers_the_question_over_a_menu_and_keeps_the_menu() {
    let mut phone = draft();
    phone.change(|state| state.party_menu_open = true);
    assert!(phone.exists("phone-code-draft") && !phone.exists("phone-party-menu"));
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CancelPrompt]);
    assert!(!phone.exists("phone-code-draft") && phone.exists("phone-party-menu"));
    assert!(phone.back());
    assert!(!phone.exists("phone-party-menu") && phone.exists("phone-party"));
}

// --- A new code ---

#[test]
fn a_new_code_is_asked_about_and_then_shown_once() {
    let mut phone = draft();
    assert!(!phone.window.ringed());
    let hint = "One new person can join Night Shift with it, once.";
    assert!(texts(&phone, "phone-code-draft").contains(&hint.to_owned()));
    let code = made(&mut phone);
    assert!(!phone.exists("phone-code-draft") && phone.exists("phone-code-made"));
    assert_eq!(texts(&phone, "phone-code"), code.lines());
    assert_eq!(phone.window.text("phone-code-validity"), code.validity);

    phone.tap_in_sheet("phone-code-copy");
    phone.tap_in_sheet("phone-code-copy-link");
    assert_eq!(
        phone.sent(),
        [
            Command::Admin(AdminCommand::CopyNewJoinCode),
            Command::Admin(AdminCommand::CopyJoinLink)
        ]
    );
    assert!(phone.exists("phone-code-made"), "copying closes nothing");
    phone.tap_in_sheet("phone-code-close");
    assert_eq!(phone.sent(), [Command::CancelPrompt]);
    assert!(!phone.exists("phone-code-made"));
}

#[test]
fn a_code_that_was_made_goes_by_its_button_alone() {
    for with_motion in [false, true] {
        let mut phone = draft();
        if with_motion {
            phone.with_motion();
        }
        made(&mut phone);
        let x = SIZE.0 as f32 / 2.0;
        phone.tap((x, 60.0));
        assert!(phone.exists("phone-code-made"), "a tap, {with_motion}");
        let (_, top, _, height) = phone.in_sheet("phone-code-validity");
        phone.swipe((x, top + height / 2.0), (x, SIZE.1 as f32 - 10.0));
        assert!(phone.exists("phone-code-made"), "a drag, {with_motion}");
        assert_eq!(phone.sent(), []);
    }
}

#[test]
fn a_draft_is_put_away_like_any_sheet() {
    let mut phone = draft();
    phone.tap((SIZE.0 as f32 / 2.0, 60.0));
    assert_eq!(phone.sent(), [Command::CancelPrompt]);
    assert!(!phone.exists("phone-code-draft"));
}

#[test]
fn the_choices_open_in_the_same_sheet() {
    let mut phone = draft();
    let value = |phone: &Phone, row: &str| texts(phone, row).last().cloned().unwrap_or_default();
    phone.tap_in_sheet("phone-code-expires");
    let opened = Command::OpenList(ListField::PromptCodeExpires);
    assert_eq!(phone.sent(), [opened]);
    assert!(phone.exists("phone-choice") && !phone.exists("phone-code-draft"));
    assert_eq!(phone.window.text("phone-choice-title"), "Expires in");
    let options = texts(&phone, "phone-choice");
    phone.tap_in_sheet("phone-option-0");
    assert_eq!(phone.sent(), [Command::ChooseListOption(0)]);
    assert!(phone.exists("phone-code-draft"));
    assert_eq!(value(&phone, "phone-code-expires"), options[1]);

    // Back leaves the list and not the sheet, by either way.
    let role = value(&phone, "phone-code-role");
    phone.tap_in_sheet("phone-code-role");
    phone.tap_in_sheet("phone-choice-back");
    assert!(phone.exists("phone-code-draft"));
    phone.tap_in_sheet("phone-code-role");
    assert!(phone.back());
    assert!(phone.exists("phone-code-draft"));
    assert_eq!(value(&phone, "phone-code-role"), role);

    // A sheet that is put away takes its open list with it.
    phone.tap_in_sheet("phone-code-role");
    phone.tap((SIZE.0 as f32 / 2.0, 60.0));
    let state = phone.window.model.snapshot();
    assert!(state.open_list.is_none() && state.prompt.is_none());
    assert!(!phone.exists("phone-choice"));
}

#[test]
fn every_wide_button_has_the_same_corners() {
    let corners = |phone: &mut Phone, id: &str, sheet: bool| {
        let (x, y, width, height) = if sheet {
            phone.in_sheet(id)
        } else {
            phone.bounds(id)
        };
        let quads = phone.window.tree.painted_quads();
        let ground = quads
            .into_iter()
            .find(|quad| (quad.x, quad.y, quad.width, quad.height) == (x, y, width, height))
            .unwrap_or_else(|| panic!("{id} is not painted"));
        let found = ground.border_radius.expect("its corners are round");
        let found = [
            found.top_left,
            found.top_right,
            found.bottom_left,
            found.bottom_right,
        ];
        assert_eq!(found, [RADIUS_CONTROL; 4], "{id}");
    };
    let mut phone = Phone::new(fixtures::glass_home(&Pictures::none()));
    corners(&mut phone, "phone-join", false);
    let mut phone = draft();
    for id in ["make", "cancel"] {
        corners(&mut phone, &format!("phone-code-{id}"), true);
    }
    made(&mut phone);
    for id in ["copy", "copy-link", "close"] {
        corners(&mut phone, &format!("phone-code-{id}"), true);
    }
}

#[test]
fn one_role_is_no_choice() {
    let mut phone = Phone::new(party());
    phone.change(|state| {
        let roles = &mut state.party_admin.roles.list;
        roles.retain(|role| matches!(role.kind, RoleKind::Owner | RoleKind::Everyone));
    });
    phone.press(MORE);
    phone.tap_in_sheet("phone-party-menu-code");
    assert!(phone.exists("phone-code-expires") && !phone.exists("phone-code-role"));
}

#[test]
fn the_note_has_an_end_and_enter_makes_the_code() {
    let mut phone = draft();
    phone.tap_in_sheet("phone-code-note");
    assert_eq!(phone.window.focused().as_deref(), Some("phone-code-note"));
    let note = |phone: &Phone| phone.window.model.prompt_name_signal().get();
    for _ in 0..MAX_LABEL_CHARS + 3 {
        phone.window.key("x");
    }
    phone.settle();
    assert_eq!(note(&phone).chars().count(), MAX_LABEL_CHARS);

    // The key of the keyboard of the device puts only that away.
    phone.safe_area(KEYBOARD);
    phone.window.key("Enter");
    assert_eq!(phone.sent(), []);
    assert_eq!(phone.window.focused(), None);
    phone.safe_area(SAFE);

    phone.tap_in_sheet("phone-code-note");
    phone.window.key("Enter");
    phone.settle();
    assert_eq!(phone.sent(), [Command::AcceptPrompt]);
    assert!(phone.exists("phone-code-made"));
}

/// Moves the keyboard on until `id` has it.
fn tab_to(phone: &mut Phone, id: &str) {
    for _ in 0..20 {
        if phone.window.focused().as_deref() == Some(id) {
            return;
        }
        phone.window.key("Tab");
    }
    panic!("no Tab leads to {id}");
}

#[test]
fn the_keyboard_stays_in_the_sheet_through_its_lists() {
    let mut phone = draft();
    let focused = |phone: &mut Phone, id: &str| {
        phone.settle();
        assert_eq!(phone.window.focused().as_deref(), Some(id));
        assert!(phone.window.ringed(), "no ring on {id}");
    };
    for (row, title) in [("role", "Role"), ("expires", "Expires in")] {
        let row = format!("phone-code-{row}");
        for leaves in ["Enter", "Escape"] {
            tab_to(&mut phone, &row);
            phone.window.key("Enter");
            phone.settle();
            assert_eq!(phone.window.text("phone-choice-title"), title);
            let list = phone.window.model.open_list().expect("the list is open");
            let chosen = list.options.iter().position(|option| option.selected);
            let chosen = format!("phone-option-{}", chosen.expect("one is chosen"));
            focused(&mut phone, &chosen);
            phone.window.key(leaves);
            focused(&mut phone, &row);
        }
    }

    // A finger leaves no ring behind.
    let mut phone = draft();
    phone.tap_in_sheet("phone-code-role");
    assert!(!phone.window.ringed());
    phone.tap_in_sheet("phone-choice-back");
    assert!(!phone.window.ringed());
}

#[test]
fn the_keyboard_finds_what_is_chosen_far_down_a_long_list() {
    let mut phone = draft();
    phone.change(|state| {
        let roles = &mut state.party_admin.roles.list;
        let role = roles.last().cloned().expect("a role");
        roles.extend((1..=80).map(|number| Role {
            id: RoleId(1000 + number),
            name: format!("Role {number}"),
            kind: RoleKind::Custom,
            ..role.clone()
        }));
        if let Some(Prompt::JoinCode(code)) = &mut state.prompt {
            code.role = RoleId(1070);
        }
    });
    tab_to(&mut phone, "phone-code-role");
    phone.window.key("Enter");
    phone.settle();
    let focused = phone.window.focused().expect("the focus is in the list");
    assert!(texts(&phone, &focused).contains(&"Role 70".to_owned()));
    let (_, top, _, height) = phone.in_sheet("sheet");
    let (_, y, _, row) = phone.in_sheet(&focused);
    assert!(y >= top && y + row <= top + height, "{focused} is at {y}");
}

// --- The notices over a sheet ---

/// The place of the first thing painted at `bounds` among all that is.
fn painted_as(phone: &Phone, bounds: (f32, f32, f32, f32)) -> usize {
    let quads = phone.window.tree.painted_quads();
    let at = |quad: &Quad| (quad.x, quad.y, quad.width, quad.height) == bounds;
    quads.iter().position(at).expect("it is painted")
}

#[test]
fn a_notice_stands_over_the_sheet_and_goes_by_a_tap() {
    let sideways = SafeAreaInsets {
        top: 0.0,
        bottom: 21.0,
        ..SAFE
    };
    for (size, safe) in [(SIZE, SAFE), ((844, 390), sideways)] {
        for is_made in [false, true] {
            let mut phone = Phone::sized(party(), size, safe);
            phone.press(MORE);
            phone.tap_in_sheet("phone-party-menu-code");
            let sheet = if is_made {
                phone.window.model.dispatch(Command::AcceptPrompt);
                phone.settle();
                // This one the button of the sheet brings.
                phone.tap_in_sheet("phone-code-copy");
                "phone-code-made"
            } else {
                let toast = fixtures::glass_notices(&Pictures::none()).toasts.remove(0);
                phone.change(|state| state.toasts.push(Toast { id: 1, ..toast }));
                "phone-code-draft"
            };
            let what = format!("{sheet} at {size:?}");
            let notice = phone.bounds("phone-notice-1");
            let scrim = (0.0, 0.0, size.0 as f32, size.1 as f32);
            let (x, y, width, height) = phone.in_sheet("sheet");
            let over = painted_as(&phone, notice);
            // The last thing over the whole window is the scrim.
            let quads = phone.window.tree.painted_quads();
            let last_whole = quads
                .iter()
                .rposition(|quad| (quad.x, quad.y, quad.width, quad.height) == scrim);
            assert!(Some(over) > last_whole, "{what}: under the scrim");
            assert!(over > painted_as(&phone, (x, y, width, height)), "{what}");

            phone.sent();
            phone.tap((notice.0 + notice.2 / 2.0, notice.1 + notice.3 / 2.0));
            assert_eq!(phone.sent(), [Command::DismissToast(1)], "{what}");
            assert!(
                !phone.exists("phone-notice-1") && phone.exists(sheet),
                "{what}"
            );
        }
    }
}

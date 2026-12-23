//! A join code from the menu of a party: what it is to be, the list of one
//! of its choices, and the code itself, which is shown this once.

use lurq::{
    app::events::{MouseEvent, TextInputEvent},
    components::{Button, Column, ReturnKey, Row, TextInput},
    core::ElementRef,
    layout::{Alignment, text_style::TextAlign},
};

use parties_proto::limits::MAX_LABEL_CHARS;

use super::{
    buttons::{able, icon_target, wide_button},
    connection_lost::lost_in_front,
    field::{field, input},
    frame::{Frame, GAP, ICON, MARGIN, TARGET},
    long_list::{LongList, placed},
    navigation::Navigation,
    rows::first,
    sheet_parts::{GROUP_ROW, RULE, SPACE, TOP, group, group_row, grouped, leads_on, rule, sheet},
};
use crate::{
    commands::{AdminCommand, Command},
    components::{
        control::{Named, Role, Said},
        icon::{Icon, icon},
        on_enter,
        surface::{FILL, surfaced},
    },
    model::{ListField, ListOption, NewJoinCode, OpenList, RoleKind},
    msg,
    theme::{
        TextRole, Tokens,
        typography::{fixed, paragraph, text},
    },
    view_model::ShellModel,
};

/// What of a new code gets the focus.
#[derive(Default)]
pub(super) struct Targets {
    /// The field for who it is for.
    pub(super) note: ElementRef,
    role: ElementRef,
    expires: ElementRef,
    /// What is chosen in the open list.
    pub(super) chosen: ElementRef,
}

impl Targets {
    /// The row that opens the list of `field`.
    pub(super) fn row(&self, field: ListField) -> &ElementRef {
        if field == ListField::PromptCodeRole {
            &self.role
        } else {
            &self.expires
        }
    }
}

/// The code that is asked about, before it is made.
pub(super) fn draft(
    tokens: &Tokens,
    frame: &Frame,
    navigation: &Navigation,
    code: &NewJoinCode,
    targets: &Targets,
) -> Column {
    let model = navigation.model();
    let can_make = lost_in_front(model).is_none();
    let hint = msg::phone_code_hint(&model.party().name);
    let words = Column::new()
        .width(FILL)
        .spacing(6.0)
        .child(text(
            TextRole::HeadingLarge,
            tokens.text,
            msg::prompt_code_new(),
        ))
        .child(paragraph(TextRole::Body, tokens.text_secondary, &hint).width(FILL));
    let make = wide_button(
        tokens,
        (tokens.send, tokens.on_accent),
        None,
        msg::prompt_code_make(),
    );
    let cancel = wide_button(
        tokens,
        (tokens.control, tokens.text),
        None,
        msg::common_cancel(),
    );
    let buttons = Column::new()
        .width(FILL)
        .spacing(GAP)
        .child(able(
            make.id("phone-code-make"),
            can_make,
            model.command(Command::AcceptPrompt),
        ))
        .child(
            cancel
                .id("phone-code-cancel")
                .on_click(model.command(Command::CancelPrompt)),
        );
    let input = note_input(tokens, frame, navigation, &targets.note, can_make);
    let is_focused = targets.note.focus_signal().get();
    sheet(frame)
        .id("phone-code-draft")
        .child(words)
        .child(field(tokens, msg::prompt_code_note(), input, is_focused))
        .child(grouped(tokens, choices(tokens, model, code, targets)))
        .child(buttons)
}

/// The field for who the code is for. Enter makes the code; the one of the
/// keyboard of the device only puts that away.
fn note_input(
    tokens: &Tokens,
    frame: &Frame,
    navigation: &Navigation,
    note: &ElementRef,
    can_make: bool,
) -> TextInput {
    let model = navigation.model();
    let words = (msg::prompt_code_note(), msg::prompt_code_note_placeholder());
    let input = input(tokens, model.prompt_name_signal(), words)
        .id("phone-code-note")
        .ref_element(note.clone())
        .on_input(|event: TextInputEvent| {
            if event.new_value.chars().count() > MAX_LABEL_CHARS {
                event.prevent_default();
            }
        });
    let (navigation, is_up) = (navigation.clone(), frame.keyboard_up);
    on_enter(input.return_key(ReturnKey::Done), note, move || {
        if is_up {
            navigation.put_keyboard_away();
        } else if can_make {
            navigation.model().dispatch(Command::AcceptPrompt);
        }
    })
}

/// What can be chosen for the code, each with its value.
fn choices(
    tokens: &Tokens,
    model: &ShellModel,
    code: &NewJoinCode,
    targets: &Targets,
) -> Vec<Button> {
    let mut roles = model.party_admin().roles.list;
    roles.retain(|role| role.kind != RoleKind::Owner);
    let role = roles.iter().find(|role| role.id == code.role);
    let role = role.map_or("", |role| role.name.as_str());
    let opens = |id: &'static str, field: ListField, value: &str| {
        let row = group_row(tokens, None, tokens.text, title(field));
        leads_on(tokens, row, Some(value))
            .role(Role::Field)
            .id(id)
            .ref_element(targets.row(field).clone())
            .on_click(model.command(Command::OpenList(field)))
    };
    // With one role there is nothing to choose.
    let role = (roles.len() > 1).then(|| opens("phone-code-role", ListField::PromptCodeRole, role));
    let expires = opens(
        "phone-code-expires",
        ListField::PromptCodeExpires,
        &code.expires,
    );
    role.into_iter().chain([expires]).collect()
}

/// What the choice of `field` is called.
fn title(field: ListField) -> &'static str {
    if field == ListField::PromptCodeRole {
        msg::prompt_code_role()
    } else {
        msg::prompt_code_expires()
    }
}

/// The open list of a choice, in place of the draft. `scrolled` is the list
/// the sheet scrolls by, and `chosen` becomes the option that is.
pub(super) fn choice(
    tokens: &Tokens,
    frame: &Frame,
    model: &ShellModel,
    list: &OpenList,
    (scrolled, chosen): (&LongList, &ElementRef),
) -> Column {
    let shuts = model.clone();
    let back = icon_target(tokens, (tokens.control, tokens.text), Icon::Previous)
        .id("phone-choice-back")
        .on_click(move |event: MouseEvent| {
            event.stop_propagation();
            shuts.pressed(&event);
            shuts.let_go(&event);
            shuts.list_open_signal().set(false);
        });
    let head = Row::new()
        .width(FILL)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .child(back.named(msg::common_back()))
        .child(first(
            text(TextRole::HeadingLarge, tokens.text, title(list.field)).id("phone-choice-title"),
        ));
    let last = list.options.len().saturating_sub(1);
    let rows = list.options.iter().enumerate().map(|(index, option)| {
        let height = if index < last {
            GROUP_ROW + RULE
        } else {
            GROUP_ROW
        };
        ((index, option), height)
    });
    let rows = placed(rows, 0.0);
    let around = (TOP + TARGET + SPACE, frame.height);
    let is_chosen = |option: &ListOption| option.selected;
    let chosen_at = list.options.iter().position(is_chosen).unwrap_or(0);
    let options = scrolled.list_with(
        Some(chosen_at),
        &rows,
        around,
        |_| true,
        |(index, option), stop| {
            let mut row = option_row(tokens, model, *index, option).focus_row(stop);
            if *index == chosen_at {
                row = row.ref_element(chosen.clone());
            }
            let mut place = Column::new().width(FILL).child(row);
            if *index < last {
                place = place.child(rule(tokens));
            }
            (format!("option-{index}"), place.into())
        },
    );
    sheet(frame)
        .id("phone-choice")
        .child(head)
        .child(group(tokens).child(options))
}

fn option_row(tokens: &Tokens, model: &ShellModel, index: usize, option: &ListOption) -> Button {
    let row = group_row(tokens, None, tokens.text, &option.label)
        .role(Role::Choice)
        .chosen(option.selected)
        .id(format!("phone-option-{index}"))
        .on_click(model.command(Command::ChooseListOption(index)));
    if option.selected {
        row.child(icon(Icon::Check, ICON, tokens.accent))
    } else {
        row
    }
}

/// The code that was made: whole, once, and with nothing that takes it away
/// but its own button.
pub(super) fn made(
    tokens: &Tokens,
    frame: &Frame,
    model: &ShellModel,
    code: &NewJoinCode,
) -> Column {
    let warning = Row::new()
        .width(FILL)
        .spacing(MARGIN)
        .child(icon(Icon::Warning, 22.0, tokens.idle))
        .child(
            Column::new().flex(1.0).child(
                paragraph(
                    TextRole::Body,
                    tokens.text_secondary,
                    msg::phone_code_only_now(),
                )
                .width(FILL),
            ),
        );
    let shown = code.lines().iter().fold(
        surfaced!(
            Column::new()
                .id("phone-code")
                .width(FILL)
                .padding_vertical(16.0)
                .padding_horizontal(MARGIN)
                .align_items(Alignment::Center),
            tokens.control
        ),
        |shown, line| shown.child(fixed(TextRole::CodeBody, tokens.text, line)),
    );
    let validity = paragraph(TextRole::Detail, tokens.text_muted, &code.validity)
        .id("phone-code-validity")
        .width(FILL)
        .text_align(TextAlign::Center);
    let copies = |id: &'static str, look, label: &str, command: AdminCommand| {
        wide_button(tokens, look, Some(Icon::Copy), label)
            .id(id)
            .on_click(model.admin(command))
    };
    let (accent, plain) = (
        (tokens.send, tokens.on_accent),
        (tokens.control, tokens.text),
    );
    let buttons = Column::new()
        .width(FILL)
        .spacing(GAP)
        .child(copies(
            "phone-code-copy",
            accent,
            msg::prompt_code_copy(),
            AdminCommand::CopyNewJoinCode,
        ))
        .child(copies(
            "phone-code-copy-link",
            plain,
            msg::prompt_qr_copy_link(),
            AdminCommand::CopyJoinLink,
        ))
        .child(
            wide_button(tokens, plain, None, msg::common_close())
                .id("phone-code-close")
                .on_click(model.command(Command::CancelPrompt)),
        );
    sheet(frame)
        .id("phone-code-made")
        .child(text(
            TextRole::HeadingLarge,
            tokens.text,
            msg::prompt_code(),
        ))
        .child(warning)
        .child(shown)
        .child(validity)
        .child(buttons)
}

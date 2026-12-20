//! The Roles page of the party settings: the roles in their order, the
//! editor of one of them with every permission of the catalogue, and the bar
//! that holds unsaved changes.

use lurq::{
    app::events::KeyboardEvent,
    components::{Column, Rect, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar},
    icon::{Icon, icon},
    icon_button,
    party_settings::{Tall, plain_button, primary_button, role_color},
    settings::switch,
    settings_voice::field_label,
    surface::{FILL, glass, surfaced},
};
use crate::{
    commands::{AdminCommand, Command},
    model::{
        Role, RoleColor, RoleHolder, RoleKind, Roles,
        permission_copy::{PermissionCopy, PermissionSection, ROLE_COLUMNS},
    },
    theme::{
        Animated, Surface, TextRole, Tokens,
        metrics::PANEL_GAP,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{paragraph, text, text_input},
    },
    view_model::ShellModel,
};

/// Width of the card with the list of roles.
const LIST_WIDTH: f32 = 300.0;
/// Space between the edge of a card and a row that has a surface of its own.
const ROW_INSET: f32 = 18.0;
/// Space between the edge of a card and its text.
const TEXT_INSET: f32 = 28.0;
/// Height of a role, a holder and a button of the list.
const ROW: f32 = 36.0;
/// Height of the editor card.
const EDITOR: f32 = 170.0;
const FIELD: f32 = 44.0;
/// Side of a colour swatch.
const SWATCH: f32 = 24.0;
/// Height of a permission: one line for its name, one for what it grants,
/// and the hairline above it.
pub(crate) const PERMISSION_ROW: f32 = 42.0;
/// A heading of the permission list with the space around it.
pub(crate) const SECTION_HEAD: (f32, f32, f32) = (12.0, 16.0, 4.0);
/// Space between the two columns of permissions.
pub(crate) const COLUMN_GAP: f32 = 40.0;
/// The note under the Administrator permission.
const WARNING: (f32, f32) = (10.0, 58.0);
/// Height of the bar of unsaved changes.
pub(crate) const UNSAVED_BAR: f32 = 56.0;

/// The page: the list on the left, the editor and the permissions on the
/// right.
pub(crate) fn page(tokens: &Tokens, model: &ShellModel, roles: &Roles) -> Row {
    Row::new()
        .width(FILL)
        .spacing(PANEL_GAP)
        .overflow_visible()
        .child(roles_card(tokens, model, roles))
        .child(
            Column::new()
                .flex(1.0)
                .spacing(PANEL_GAP)
                .overflow_visible()
                .child(editor_card(tokens, model, &roles.draft))
                .child(permissions_card(tokens, model, roles)),
        )
}

// --- The list ---

/// A row of the list of roles. `moves` says whether the role can go up
/// and down in the order; the role in the editor shows the two arrows.
fn role_row(
    tokens: &Tokens,
    model: &ShellModel,
    role: &Role,
    current: bool,
    moves: (bool, bool),
) -> Row {
    let handle = if role.kind.pinned() {
        Icon::Lock
    } else {
        Icon::Drag
    };
    let name_color = if current {
        tokens.text
    } else {
        tokens.text_secondary
    };
    let row = Row::new()
        .id(format!("role-{}", role.id.0))
        .width(FILL)
        .height(ROW)
        .padding_custom(Padding::new().left(8.0).right(11.0))
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(icon(handle, 14.0, tokens.text_faint))
        .child(
            Rect::new(8.0, 8.0)
                .rounded(4.0)
                .background(role_color(tokens, role.color)),
        )
        .child(text(TextRole::Label, name_color, &role.name))
        .child(Spacer::new().flex(1.0));
    // Up and down in the order of the roles: a role outranks the ones
    // under it. The text of the list says "drag"; the arrows do the same
    // one place at a time.
    let row = if current && role.kind == RoleKind::Custom {
        let arrow = |id: &'static str, glyph: Icon, up: bool, can: bool| {
            let button = icon_button(
                glyph,
                13.0,
                tokens.text_secondary,
                (20.0, 20.0),
                6.0,
                tokens.control_hover.fill,
            )
            .id(id);
            if can {
                button.on_click(model.admin(AdminCommand::MoveRole { up }))
            } else {
                button.opacity(0.4).class("inert")
            }
        };
        row.child(
            Row::new()
                .spacing(2.0)
                .child(arrow("role-move-up", Icon::ArrowUp, true, moves.0))
                .child(arrow("role-move-down", Icon::ArrowDown, false, moves.1)),
        )
    } else {
        row
    };
    let row = row.child(text(
        TextRole::Caption,
        tokens.text_muted,
        &role.member_count.to_string(),
    ));
    // The owner's row is not a role anyone edits.
    if role.kind == RoleKind::Owner {
        return row;
    }
    let row = row
        .cursor(CursorIcon::Pointer)
        .pressable()
        .on_click(model.admin(AdminCommand::SelectRole(role.id)));
    let row = row.selectable(current, tokens.row_selected, tokens.row_hover.fill);
    if current { row.class("current") } else { row }
}

fn holder_row(tokens: &Tokens, model: &ShellModel, holder: &RoleHolder) -> Row {
    Row::new()
        .id(format!("role-holder-{}", holder.user.0))
        .width(FILL)
        .height(ROW)
        .padding_custom(Padding::new().left(10.0).right(5.0))
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(avatar(tokens, &holder.avatar, AvatarLook::plain(22.0)))
        .child(text(TextRole::Label, tokens.text, &holder.name))
        .child(Spacer::new().flex(1.0))
        .child(
            icon_button(
                Icon::Close,
                12.0,
                tokens.text_muted,
                (24.0, 24.0),
                RADIUS_CHIP,
                tokens.row_hover.fill,
            )
            .id(format!("role-holder-{}-remove", holder.user.0))
            .on_click(model.admin(AdminCommand::RemoveRoleHolder(holder.user))),
        )
}

/// A line of small text of the list, inset like the title of the card.
fn note(tokens: &Tokens, content: &str) -> Row {
    Row::new()
        .width(FILL)
        .height(16.0)
        .padding_horizontal(TEXT_INSET - ROW_INSET)
        .align_items(Alignment::Center)
        .child(text(TextRole::Caption, tokens.text_muted, content))
}

/// "Roles": every role in its order, and who holds the one in the editor.
fn roles_card(tokens: &Tokens, model: &ShellModel, roles: &Roles) -> Stack {
    let draft = &roles.draft;
    let hover = tokens.control_hover.fill;

    let mut list = Tall::new()
        .push(
            Row::new()
                .width(FILL)
                .height(20.0)
                .padding_horizontal(TEXT_INSET - ROW_INSET)
                .align_items(Alignment::Center)
                .child(text(TextRole::HeadingPage, tokens.text, "Roles"))
                .child(Spacer::new().flex(1.0))
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    "Higher outranks lower",
                )),
            20.0,
        )
        .gap(14.0);
    for (index, role) in roles.list.iter().enumerate() {
        if index > 0 {
            list = list.gap(2.0);
        }
        let moves = (
            roles.move_target(role.id, true).is_some(),
            roles.move_target(role.id, false).is_some(),
        );
        list = list.push(
            role_row(tokens, model, role, role.id == draft.id, moves),
            ROW,
        );
    }
    list = list
        .gap(12.0)
        .push(
            surfaced!(
                Row::new()
                    .id("role-new")
                    .width(FILL)
                    .height(ROW)
                    .spacing(8.0)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center)
                    .cursor(CursorIcon::Pointer)
                    .pressable()
                    .hover_tint(hover)
                    .on_click(model.admin(AdminCommand::NewRole)),
                tokens.control
            )
            .child(icon(Icon::Plus, 14.0, tokens.text))
            .child(text(TextRole::Label, tokens.text, "New role")),
            ROW,
        )
        .gap(21.0)
        .push(
            Row::new()
                .width(FILL)
                .height(1.0)
                .padding_horizontal(TEXT_INSET - ROW_INSET)
                .child(Rect::new(FILL, 1.0).background(tokens.hairline)),
            1.0,
        )
        .gap(13.0);

    // Who holds the role in the editor.
    if draft.kind == RoleKind::Everyone {
        list = list.push(
            note(tokens, "Every member holds this role").id("role-holders-title"),
            16.0,
        );
    } else {
        let members = if draft.member_count == 1 {
            "member"
        } else {
            "members"
        };
        list = list
            .push(
                note(
                    tokens,
                    &format!("{} \u{b7} {} {members}", draft.name, draft.member_count),
                )
                .id("role-holders-title"),
                16.0,
            )
            .gap(6.0);
        for holder in &draft.holders {
            list = list.gap(2.0).push(holder_row(tokens, model, holder), ROW);
        }
        let listed = draft.holders.len() as u32;
        if draft.member_count > listed {
            list = list.gap(6.0).push(
                note(tokens, &format!("and {} more", draft.member_count - listed)),
                16.0,
            );
        }
        let hover = tokens.row_hover.fill;
        list = list.gap(2.0).push(
            Row::new()
                .id("role-add-holder")
                .width(FILL)
                .height(ROW)
                .padding_custom(Padding::new().left(14.0).right(5.0))
                .spacing(16.0)
                .align_items(Alignment::Center)
                .rounded(RADIUS_CONTROL)
                .cursor(CursorIcon::Pointer)
                .pressable()
                .hover_fill(hover)
                .on_click(model.admin(AdminCommand::AddRoleHolder))
                .child(icon(Icon::Plus, 14.0, tokens.text_muted))
                .child(text(TextRole::Label, tokens.text_secondary, "Add member")),
            ROW,
        );
    }

    list = list.gap(20.0).push(
        Row::new()
            .width(FILL)
            .height(32.0)
            .padding_horizontal(TEXT_INSET - ROW_INSET)
            .child(
                paragraph(
                    TextRole::Caption,
                    tokens.text_muted,
                    "Higher roles win. You can edit roles below your own.",
                )
                .width(FILL),
            ),
        32.0,
    );

    let (column, height) = list.finish();
    glass(
        &tokens.panel_reading,
        column.padding_custom(
            Padding::new()
                .top(TEXT_INSET)
                .right(ROW_INSET)
                .bottom(TEXT_INSET)
                .left(ROW_INSET),
        ),
    )
    .id("roles-list")
    .width(LIST_WIDTH)
    .height(TEXT_INSET * 2.0 + height)
}

// --- The editor ---

fn swatch(tokens: &Tokens, model: &ShellModel, color: RoleColor, current: bool) -> Row {
    let ring = if current {
        tokens.text
    } else {
        tokens.control.border
    };
    let swatch = Row::new()
        .id(format!("role-color-{}", color.slug()))
        .size(SWATCH, SWATCH)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(SWATCH / 2.0)
        .background(tokens.control.fill)
        .border_inside(if current { 2.0 } else { 1.0 }, ring)
        .cursor(CursorIcon::Pointer)
        .pressable()
        .on_click(model.admin(AdminCommand::SetRoleColor(color)))
        .child(
            Rect::new(10.0, 10.0)
                .rounded(5.0)
                .background(role_color(tokens, color)),
        );
    if current {
        swatch.class("current")
    } else {
        swatch
    }
}

/// A switch with its name, taking half of the row.
fn half_switch(
    tokens: &Tokens,
    id: &'static str,
    label: &str,
    on: bool,
    toggle: impl Fn(lurq::app::events::MouseEvent) + Send + Sync + 'static,
) -> Row {
    let row = Row::new()
        .id(id)
        .flex(1.0)
        .height(24.0)
        .align_items(Alignment::Center)
        .cursor(CursorIcon::Pointer)
        .pressable()
        .on_click(toggle)
        .child(text(TextRole::Label, tokens.text, label))
        .child(Spacer::new().flex(1.0))
        .child(switch(tokens, on));
    if on { row.class("on") } else { row }
}

/// The name, the colour and the two switches of the role in the editor.
fn editor_card(tokens: &Tokens, model: &ShellModel, draft: &Role) -> Stack {
    let custom = draft.kind == RoleKind::Custom;
    let hover = tokens.control_hover.fill;

    let name: Element = if custom {
        let save = model.clone();
        text_input(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.admin_texts().role_name.clone(),
        )
        .placeholder("The name of the role")
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0)
        .on_key_down(move |event: KeyboardEvent| {
            if event.key == "Enter" {
                event.prevent_default();
                save.dispatch(Command::Admin(AdminCommand::SaveRole));
            }
        })
        .into()
    } else {
        text(TextRole::Body, tokens.text_secondary, &draft.name).into()
    };
    let name = Column::new()
        .width(240.0)
        .child(field_label(tokens, "Role name"))
        .child(Spacer::new().height(9.0))
        .child(
            surfaced!(
                Row::new()
                    .id("role-name")
                    .width(FILL)
                    .height(FIELD)
                    .padding_horizontal(12.0)
                    .align_items(Alignment::Center),
                tokens.field
            )
            .child(name),
        );

    let colours: Element = if custom {
        let mut swatches = Row::new()
            .height(FIELD)
            .spacing(8.0)
            .align_items(Alignment::Center);
        for color in RoleColor::ALL {
            swatches = swatches.child(swatch(tokens, model, color, color == draft.color));
        }
        Column::new()
            .child(field_label(tokens, "Colour"))
            .child(Spacer::new().height(9.0))
            .child(swatches)
            .into()
    } else {
        Column::new()
            .width(360.0)
            .child(Spacer::new().height(25.0))
            .child(
                Row::new().height(FIELD).align_items(Alignment::Center).child(
                    paragraph(
                        TextRole::Caption,
                        tokens.text_muted,
                        "What every member may do. It keeps its name and its place at the end of the order.",
                    )
                    .width(FILL),
                ),
            )
            .into()
    };

    let mut buttons = Row::new()
        .height(FIELD)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(
            surfaced!(
                Row::new()
                    .id("role-view-as")
                    .height(ROW)
                    .padding_horizontal(12.0)
                    .spacing(8.0)
                    .align_items(Alignment::Center)
                    .cursor(CursorIcon::Pointer)
                    .pressable()
                    .hover_tint(hover)
                    .on_click(model.admin(AdminCommand::ViewAsRole)),
                tokens.control
            )
            .child(icon(Icon::Watching, 14.0, tokens.text))
            .child(text(TextRole::Label, tokens.text, "View as role")),
        );
    if custom {
        buttons = buttons.child(
            surfaced!(
                Row::new()
                    .id("role-delete")
                    .size(ROW, ROW)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center)
                    .cursor(CursorIcon::Pointer)
                    .pressable()
                    .on_click(model.admin(AdminCommand::DeleteRole)),
                tokens.control_danger
            )
            .child(icon(Icon::Trash, 15.0, tokens.danger_icon)),
        );
    }

    let top = Row::new()
        .width(FILL)
        .spacing(24.0)
        .child(name)
        .child(colours)
        .child(Spacer::new().flex(1.0))
        .child(
            Column::new()
                .child(Spacer::new().height(25.0))
                .child(buttons),
        );

    let switches: Element = if custom {
        Row::new()
            .width(FILL)
            .height(24.0)
            .spacing(24.0)
            .align_items(Alignment::Center)
            .child(half_switch(
                tokens,
                "role-hoisted",
                "Show separately in the member list",
                draft.hoisted,
                model.admin(AdminCommand::SetRoleHoisted(!draft.hoisted)),
            ))
            .child(Rect::new(1.0, 20.0).background(tokens.hairline))
            .child(half_switch(
                tokens,
                "role-mentionable",
                "Allow anyone to mention this role",
                draft.mentionable,
                model.admin(AdminCommand::SetRoleMentionable(!draft.mentionable)),
            ))
            .into()
    } else {
        Row::new()
            .width(FILL)
            .height(24.0)
            .align_items(Alignment::Center)
            .child(text(
                TextRole::Caption,
                tokens.text_muted,
                "A member's other roles add to these permissions.",
            ))
            .into()
    };

    glass(
        &tokens.panel_reading,
        Column::new()
            .width(FILL)
            .padding_custom(
                Padding::new()
                    .top(24.0)
                    .right(TEXT_INSET)
                    .bottom(21.0)
                    .left(TEXT_INSET),
            )
            .child(top)
            .child(Spacer::new().height(18.0))
            .child(Rect::new(FILL, 1.0).background(tokens.hairline))
            .child(Spacer::new().height(13.0))
            .child(switches),
    )
    .id("role-editor")
    .width(FILL)
    .height(EDITOR)
}

// --- The permissions ---

/// The heading of a group of permissions.
pub(crate) fn section_head(tokens: &Tokens, title: &str) -> Column {
    Column::new()
        .width(FILL)
        .child(Spacer::new().height(SECTION_HEAD.0))
        .child(
            Row::new()
                .height(SECTION_HEAD.1)
                .align_items(Alignment::Center)
                .child(text(TextRole::Control, tokens.text_muted, title)),
        )
        .child(Spacer::new().height(SECTION_HEAD.2))
}

/// The name of a permission and what it grants, in `row`, with the
/// hairline that separates it from the one above; `controls` stand at its
/// end.
pub(crate) fn permission_line(
    tokens: &Tokens,
    (label, hint): (&str, &str),
    first: bool,
    row: Row,
    controls: Vec<Element>,
) -> Column {
    let line: Element = if first {
        Spacer::new().height(1.0).into()
    } else {
        Rect::new(FILL, 1.0).background(tokens.hairline).into()
    };
    let mut row = row
        .width(FILL)
        .height(PERMISSION_ROW - 1.0)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(
            Column::new()
                .flex(1.0)
                .spacing(1.0)
                .child(text(TextRole::Label, tokens.text, label))
                .child(text(TextRole::Caption, tokens.text_muted, hint)),
        );
    for control in controls {
        row = row.child(control);
    }
    Column::new()
        .width(FILL)
        .height(PERMISSION_ROW)
        .child(line)
        .child(row)
}

fn permission_row(
    tokens: &Tokens,
    model: &ShellModel,
    entry: &PermissionCopy,
    (on, changed): (bool, bool),
    first: bool,
) -> Column {
    let slug = entry.slug();
    let row = Row::new()
        .id(format!("role-perm-{slug}"))
        .cursor(CursorIcon::Pointer)
        .pressable()
        .on_click(model.admin(AdminCommand::SetRolePermission(entry.flag, !on)));
    let row = if on { row.class("on") } else { row };
    let mut controls: Vec<Element> = Vec::new();
    if changed {
        controls.push(
            surfaced!(
                Row::new()
                    .id(format!("role-perm-{slug}-changed"))
                    .height(20.0)
                    .padding_horizontal(8.0)
                    .align_items(Alignment::Center),
                Surface {
                    radius: 6.0,
                    ..tokens.chip_mine
                }
            )
            .child(text(TextRole::Micro, tokens.accent_text, "Changed"))
            .into(),
        );
    }
    controls.push(switch(tokens, on).into());
    permission_line(tokens, (entry.label, entry.hint), first, row, controls)
}

/// The height of a column of sections with `rows` permissions in all.
pub(crate) fn column_height(sections: usize, rows: usize) -> f32 {
    sections as f32 * (SECTION_HEAD.0 + SECTION_HEAD.1 + SECTION_HEAD.2)
        + rows as f32 * PERMISSION_ROW
}

fn permission_column(
    tokens: &Tokens,
    model: &ShellModel,
    roles: &Roles,
    sections: &[PermissionSection],
) -> (Column, f32) {
    let changed = roles.changed_permissions();
    let held = roles.draft.permissions;
    let mut column = Column::new().flex(1.0);
    let mut rows = 0;
    for section in sections {
        column = column.child(section_head(tokens, section.kind.title()));
        for (index, entry) in section.entries.iter().enumerate() {
            column = column.child(permission_row(
                tokens,
                model,
                entry,
                (held.contains(entry.flag), changed.contains(entry.flag)),
                index == 0,
            ));
        }
        rows += section.entries.len();
    }
    (column, column_height(sections.len(), rows))
}

/// "Permissions": every permission of the catalogue, in two columns.
fn permissions_card(tokens: &Tokens, model: &ShellModel, roles: &Roles) -> Stack {
    let (left, left_height) = permission_column(tokens, model, roles, ROLE_COLUMNS[0]);
    let (right, right_height) = permission_column(tokens, model, roles, ROLE_COLUMNS[1]);
    // The Administrator permission ends the right column; its warning
    // stands under it.
    let right = right
        .child(Spacer::new().height(WARNING.0))
        .child(
            surfaced!(
                Row::new()
                    .id("role-administrator-note")
                    .width(FILL)
                    .height(WARNING.1)
                    .padding_horizontal(13.0)
                    .spacing(12.0)
                    .align_items(Alignment::Center),
                tokens.card
            )
            .child(icon(Icon::Warning, 16.0, tokens.text_secondary))
            .child(
                paragraph(
                    TextRole::Caption,
                    tokens.text_secondary,
                    "Administrators bypass channel overrides. Give this only to people you trust like yourself.",
                )
                .flex(1.0),
            ),
        );
    let right_height = right_height + WARNING.0 + WARNING.1;
    let body = left_height.max(right_height);

    glass(
        &tokens.panel_reading,
        Column::new()
            .width(FILL)
            .padding_custom(
                Padding::new()
                    .top(24.0)
                    .right(TEXT_INSET)
                    .bottom(TEXT_INSET)
                    .left(TEXT_INSET),
            )
            .child(
                Row::new()
                    .width(FILL)
                    .height(20.0)
                    .align_items(Alignment::Center)
                    .child(text(TextRole::HeadingPage, tokens.text, "Permissions"))
                    .child(Spacer::new().flex(1.0))
                    .child(text(
                        TextRole::Caption,
                        tokens.text_muted,
                        "Applies in every channel unless a channel overrides it",
                    )),
            )
            .child(Spacer::new().height(2.0))
            .child(
                Row::new()
                    .width(FILL)
                    .spacing(COLUMN_GAP)
                    .child(left)
                    .child(right),
            ),
    )
    .id("role-permissions")
    .width(FILL)
    .height(24.0 + 20.0 + 2.0 + body + TEXT_INSET)
}

// --- Unsaved changes ---

/// The bar under the page while the editor holds changes that are not
/// saved; `None` when it holds none.
pub(crate) fn unsaved_bar(tokens: &Tokens, model: &ShellModel, roles: &Roles) -> Option<Stack> {
    let summary = roles.change_summary()?;
    Some(
        glass(
            &tokens.panel,
            Row::new()
                .width(FILL)
                .height(FILL)
                .padding_custom(Padding::new().left(20.0).right(10.0))
                .spacing(12.0)
                .align_items(Alignment::Center)
                .child(Rect::new(8.0, 8.0).rounded(4.0).background(tokens.accent))
                .child(text(TextRole::LabelStrong, tokens.text, "Unsaved changes"))
                .child(
                    text(TextRole::Body, tokens.text_secondary, &summary)
                        .id("roles-unsaved-summary"),
                )
                .child(Spacer::new().flex(1.0))
                .child(
                    plain_button(tokens, "roles-reset", "Reset")
                        .on_click(model.admin(AdminCommand::ResetRole)),
                )
                .child(
                    primary_button(tokens, "roles-save", None, "Save changes")
                        .on_click(model.admin(AdminCommand::SaveRole)),
                ),
        )
        .id("roles-unsaved")
        .width(FILL)
        .height(UNSAVED_BAR),
    )
}

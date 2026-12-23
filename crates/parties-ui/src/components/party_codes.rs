//! The Join codes page of the party settings: the codes with what became of
//! them, the defaults for new ones, and the panel that shows a code in full
//! once, right after it was created.

use lurq::{
    components::{Column, Rect, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{Element, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar},
    beside,
    control::{Grouped, Named, Said, control, filled},
    icon::{Icon, icon},
    icon_button,
    list_popup::opens_list,
    party_settings::{
        Tall, filter_chip, list_field, primary_button, role_badge, role_color, setting,
    },
    settings::card,
    settings_voice::field_label,
    surface::{FILL, glass, surfaced},
};
use crate::{
    commands::AdminCommand,
    model::{
        CodeFilter, CodeStatus, JoinCodeRow, JoinCodes, ListField, NewJoinCode, PartyAdmin, Roles,
    },
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        metrics::PANEL_GAP,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{paragraph, text, text_input},
    },
    view_model::ShellModel,
};

const PADDING: f32 = 28.0;
const TOOLBAR: f32 = 36.0;
/// Height of a code: the hairline above and the row.
const ROW: f32 = 48.0;
/// The columns: the status takes the width that is left.
const CODE_WIDTH: f32 = 162.0;
const CREATOR_WIDTH: f32 = 120.0;
const ROLE_WIDTH: f32 = 128.0;
const EXPIRES_WIDTH: f32 = 108.0;
/// Width of the panel of a new code.
const PANEL_WIDTH: f32 = 340.0;
const FIELD: f32 = 44.0;
/// Height of a setting of "Defaults and limits" and of its list.
const SETTING: f32 = 40.0;
const SETTING_LIST: f32 = 160.0;

/// The page: the codes and the defaults, and the new code next to them
/// while there is one.
pub(crate) fn page(tokens: &Tokens, model: &ShellModel, admin: &PartyAdmin) -> Element {
    let codes = &admin.join_codes;
    // The table has all its columns where it has the width for them: in
    // a window as wide as the design, or with no panel beside it.
    let compact = tokens.fit.narrow || (codes.created.is_some() && !tokens.fit.roomy);
    let cards = Column::new()
        .width(FILL)
        .spacing(PANEL_GAP)
        .overflow_visible()
        .child(codes_card(tokens, model, codes, &admin.roles, compact))
        .child(defaults_card(tokens, model, codes));
    match &codes.created {
        // In a narrow window the new code stands above the table: it is
        // what the user asked for.
        Some(created) => beside(
            tokens,
            PANEL_GAP,
            new_code_panel(tokens, model, created, &admin.roles),
            cards,
            tokens.fit.narrow,
        ),
        None => cards.into(),
    }
}

// --- The list ---

/// The first half of a code and dots for the half the party does not keep.
fn masked(prefix: &str) -> String {
    format!("{prefix}-\u{b7}\u{b7}\u{b7}\u{b7}\u{b7}")
}

fn status_chip(tokens: &Tokens, status: CodeStatus) -> Row {
    let (surface, color) = match status {
        CodeStatus::Unused => (tokens.chip_mine, tokens.accent_text),
        CodeStatus::Used | CodeStatus::Expired => (tokens.control, tokens.text_secondary),
        CodeStatus::Revoked => (tokens.control_danger, tokens.danger_label),
    };
    surfaced!(
        Row::new()
            .height(18.0)
            .padding_horizontal(6.0)
            .align_items(Alignment::Center),
        Surface {
            radius: 5.0,
            ..surface
        }
    )
    .child(text(TextRole::MicroStrong, color, status.label()))
}

fn code_row(
    tokens: &Tokens,
    model: &ShellModel,
    roles: &Roles,
    code: &JoinCodeRow,
    compact: bool,
) -> Column {
    let live = code.status == CodeStatus::Unused;
    let (strong, plain) = if live {
        (tokens.text, tokens.text_body)
    } else {
        (tokens.text_muted, tokens.text_muted)
    };
    let id = code.id;

    let role: Element = match roles.get(code.role) {
        Some(role) => role_badge(tokens, role, !live).into(),
        None => Spacer::new().into(),
    };
    let row = Row::new()
        .id(format!("code-{id}"))
        .width(FILL)
        .flex(1.0)
        .align_items(Alignment::Center);
    let prefix = text(TextRole::CodeBody, strong, &masked(&code.prefix));
    // Where the table is narrow, who made the code stands under it.
    let row = if compact {
        row.child(
            Column::new()
                .width(CODE_WIDTH)
                .spacing(1.0)
                .child(prefix)
                .child(
                    Row::new()
                        .spacing(6.0)
                        .align_items(Alignment::Center)
                        .child(avatar(
                            tokens,
                            &code.creator_avatar,
                            AvatarLook::plain(14.0).dimmed(!live),
                        ))
                        .child(text(TextRole::Caption, tokens.text_muted, &code.creator)),
                ),
        )
    } else {
        row.child(Row::new().width(CODE_WIDTH).child(prefix)).child(
            Row::new()
                .width(CREATOR_WIDTH)
                .spacing(10.0)
                .align_items(Alignment::Center)
                .child(avatar(
                    tokens,
                    &code.creator_avatar,
                    AvatarLook::plain(20.0).dimmed(!live),
                ))
                .child(text(TextRole::Detail, plain, &code.creator)),
        )
    };
    let mut row = row
        .child(Row::new().width(ROLE_WIDTH).child(role))
        .child(
            Row::new()
                .width(EXPIRES_WIDTH)
                .child(text(TextRole::Detail, plain, &code.expires)),
        )
        .child(
            Column::new()
                .flex(1.0)
                .spacing(3.0)
                .child(
                    Row::new()
                        .id(format!("code-{id}-status"))
                        .child(status_chip(tokens, code.status)),
                )
                .child(text(TextRole::Caption, tokens.text_muted, &code.note)),
        );
    if live {
        let hover = tokens.control_hover.fill;
        row = row.child(
            surfaced!(
                control(tokens)
                    .id(format!("code-{id}-revoke"))
                    .height(28.0)
                    .padding_horizontal(10.0)
                    .align_items(Alignment::Center)
                    .hover_tint(hover)
                    .on_click(model.admin(AdminCommand::RevokeJoinCode(id))),
                Surface {
                    radius: RADIUS_CHIP,
                    ..tokens.control
                }
            )
            .child(text(TextRole::Control, tokens.text, msg::codes_revoke())),
        );
    }
    Column::new()
        .width(FILL)
        .height(ROW)
        .child(Rect::new(FILL, 1.0).background(tokens.hairline))
        .child(row)
}

/// The codes: the filters, the button that creates one, and the table.
fn codes_card(
    tokens: &Tokens,
    model: &ShellModel,
    codes: &JoinCodes,
    roles: &Roles,
    compact: bool,
) -> Stack {
    // The button goes under the filters where the two do not fit a line.
    let toolbar = Row::new()
        .width(FILL)
        .min_height(TOOLBAR)
        .spacing(8.0)
        .wrap()
        .align_items(Alignment::Center);
    let mut filters = Row::new()
        .arrows()
        .spacing(8.0)
        .align_items(Alignment::Center);
    for filter in CodeFilter::ALL {
        let count = filter.counted().then(|| codes.count(filter) as u32);
        filters = filters.child(
            filter_chip(
                tokens,
                format!("codes-filter-{}", filter.slug()),
                filter.label(),
                count,
                codes.filter == filter,
            )
            .on_click(model.admin(AdminCommand::SetCodeFilter(filter))),
        );
    }
    let toolbar = toolbar.child(filters).child(Spacer::new().flex(1.0)).child(
        primary_button(
            tokens,
            "codes-create",
            Some(Icon::Plus),
            msg::codes_create(),
        )
        .on_click(model.admin(AdminCommand::CreateJoinCode)),
    );

    let head = |title: &str| text(TextRole::Control, tokens.text_muted, title);
    let header = Row::new()
        .width(FILL)
        .height(16.0)
        .align_items(Alignment::Center);
    let header = if compact {
        header.child(
            Row::new()
                .width(CODE_WIDTH)
                .child(head(msg::codes_column_code_by())),
        )
    } else {
        header
            .child(
                Row::new()
                    .width(CODE_WIDTH)
                    .child(head(msg::codes_column_code())),
            )
            .child(
                Row::new()
                    .width(CREATOR_WIDTH)
                    .child(head(msg::codes_column_by())),
            )
    };
    let header = header
        .child(
            Row::new()
                .width(ROLE_WIDTH)
                .child(head(msg::codes_column_role())),
        )
        .child(
            Row::new()
                .width(EXPIRES_WIDTH)
                .child(head(msg::codes_column_expires())),
        )
        .child(Row::new().flex(1.0).child(head(msg::codes_column_status())));

    let visible = codes.visible();
    let mut table = Tall::new()
        .push(toolbar, TOOLBAR)
        .gap(20.0)
        .push(header, 16.0)
        .gap(9.0);
    let mut rows = Tall::new();
    for code in &visible {
        rows = rows.push(code_row(tokens, model, roles, code, compact), ROW);
    }
    table = table.group(rows);
    if visible.is_empty() {
        table = table.push(
            Column::new()
                .width(FILL)
                .height(ROW)
                .child(Rect::new(FILL, 1.0).background(tokens.hairline))
                .child(
                    Row::new()
                        .id("codes-empty")
                        .width(FILL)
                        .flex(1.0)
                        .align_items(Alignment::Center)
                        .justify(Justify::Center)
                        .child(text(
                            TextRole::Detail,
                            tokens.text_muted,
                            msg::codes_none_such(),
                        )),
                ),
            ROW,
        );
    }
    table = table
        .push(Rect::new(FILL, 1.0).background(tokens.hairline), 1.0)
        .gap(14.0)
        .push(
            Row::new()
                .width(FILL)
                .min_height(16.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .child(icon(Icon::Lock, 13.0, tokens.text_muted))
                .child(
                    paragraph(
                        TextRole::Caption,
                        tokens.text_muted,
                        msg::codes_stored_hashed(),
                    )
                    .flex(1.0),
                ),
            16.0,
        );

    let (column, _) = table.finish();
    glass(&tokens.panel_reading, column.padding(PADDING))
        .id("codes-card")
        .width(FILL)
}

/// "Defaults and limits": what a new code gets when its creator does not
/// choose.
fn defaults_card(tokens: &Tokens, model: &ShellModel, codes: &JoinCodes) -> Stack {
    let list = |id: &'static str, field: ListField, value: &str| {
        opens_list(model, field, list_field(tokens, id, None, value))
            .called(msg::codes_per_member())
            .width(SETTING_LIST)
            .height(SETTING)
    };
    card(
        tokens,
        "codes-defaults",
        msg::codes_limits(),
        None,
        None,
        SETTING,
        Column::new().width(FILL).child(setting(
            tokens,
            (msg::codes_per_member(), msg::codes_per_member_hint()),
            list(
                "codes-per-member",
                ListField::CodesPerMember,
                &codes.unused_per_member,
            ),
            SETTING,
        )),
    )
}

// --- The new code ---

/// A field of the panel that shows a value in the code face.
fn code_box(tokens: &Tokens, id: &'static str, height: f32) -> Column {
    surfaced!(
        Column::new()
            .id(id)
            .width(FILL)
            .height(height)
            .padding_horizontal(12.0)
            .justify(Justify::Center),
        tokens.field
    )
}

/// A line of the new code in its box, and the room above and below the
/// lines.
const CODE_LINE: f32 = 18.0;
const CODE_BOX_PADDING: f32 = 14.0;

/// The code in full and what it was created with. The code names the
/// party's address and key, so it is all there is to hand over; the QR
/// code holds the same. Closing the panel is the last time the code is
/// seen.
fn new_code_panel(
    tokens: &Tokens,
    model: &ShellModel,
    created: &NewJoinCode,
    roles: &Roles,
) -> Stack {
    let hover = tokens.control_hover.fill;
    let lines = created.lines();
    let code_box_height = lines.len() as f32 * CODE_LINE + 2.0 * CODE_BOX_PADDING;
    let mut shown = Column::new()
        .id("new-code-text")
        .align_items(Alignment::Center);
    for (index, line) in lines.iter().enumerate() {
        shown = shown.child(
            Row::new()
                .height(CODE_LINE)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::Code, tokens.text, line).id(format!("new-code-line-{index}")),
                ),
        );
    }

    let role = {
        let mut field = surfaced!(
            control(tokens)
                .called(msg::codes_role())
                .id("new-code-role")
                .flex(1.0)
                .height(FIELD)
                .padding_horizontal(12.0)
                .spacing(8.0)
                .align_items(Alignment::Center),
            tokens.field
        );
        if let Some(role) = roles.get(created.role) {
            field = field
                .child(
                    Rect::new(8.0, 8.0)
                        .rounded(4.0)
                        .background(role_color(tokens, role.color)),
                )
                .child(text(TextRole::Body, tokens.text, &role.name));
        }
        opens_list(
            model,
            ListField::NewCodeRole,
            field.child(Spacer::new().flex(1.0)).child(icon(
                Icon::CaretDown,
                13.0,
                tokens.text_muted,
            )),
        )
    };
    let expires = opens_list(
        model,
        ListField::NewCodeExpires,
        list_field(tokens, "new-code-expires", None, &created.expires),
    )
    .called(msg::codes_column_expires())
    .flex(1.0)
    .height(FIELD);
    let fields = Row::new()
        .width(FILL)
        .height(FIELD)
        .spacing(10.0)
        .child(role)
        .child(expires);
    let labels = Row::new()
        .width(FILL)
        .height(16.0)
        .spacing(10.0)
        .child(
            Row::new()
                .flex(1.0)
                .child(field_label(tokens, msg::codes_role())),
        )
        .child(
            Row::new()
                .flex(1.0)
                .child(field_label(tokens, msg::codes_column_expires())),
        );
    let note_box = surfaced!(
        Row::new()
            .id("new-code-note")
            .width(FILL)
            .height(FIELD)
            .padding_horizontal(12.0)
            .align_items(Alignment::Center),
        tokens.field
    );
    let heading = Row::new()
        .width(FILL)
        .height(24.0)
        .spacing(9.0)
        .align_items(Alignment::Center)
        .child(icon(Icon::CheckCircle, 17.0, tokens.accent))
        .child(text(TextRole::HeadingPage, tokens.text, msg::codes_new()))
        .child(Spacer::new().flex(1.0))
        .child(
            icon_button(
                tokens,
                Icon::Close,
                13.0,
                tokens.text_muted,
                (28.0, 28.0),
                RADIUS_CHIP,
                tokens.row_hover.fill,
            )
            .id("new-code-close")
            .on_click(model.admin(AdminCommand::CloseNewJoinCode))
            .named(msg::common_close()),
        );

    // Before it is made: who it is for and how long it lives, and the
    // button that makes it. Nothing is sent before.
    if !created.is_made() {
        let content = Tall::new()
            .push(heading, 24.0)
            .gap(11.0)
            .push(
                paragraph(
                    TextRole::Caption,
                    tokens.text_secondary,
                    msg::codes_new_hint(),
                )
                .id("new-code-hint")
                .width(FILL)
                .min_height(32.0),
                32.0,
            )
            .gap(17.0)
            .push(labels, 16.0)
            .gap(9.0)
            .push(fields, FIELD)
            .gap(12.0)
            .push(field_label(tokens, msg::codes_note()), 16.0)
            .gap(9.0)
            .push(
                note_box.child(
                    text_input(
                        TextRole::Body,
                        tokens.text,
                        tokens.text_muted,
                        model.admin_texts().code_note.clone(),
                    )
                    .called(msg::codes_note())
                    .placeholder(msg::codes_note_placeholder())
                    .caret_color(tokens.accent)
                    .selection_color(tokens.accent_line)
                    .flex(1.0),
                ),
                FIELD,
            )
            .gap(20.0)
            .push(
                primary_button(tokens, "new-code-make", None, msg::codes_make())
                    .width(FILL)
                    .on_click(model.admin(AdminCommand::MakeJoinCode)),
                40.0,
            );
        return panel(tokens, content);
    }

    let content = Tall::new()
        .gap(2.0)
        .push(heading, 24.0)
        .gap(11.0)
        .push(
            paragraph(
                TextRole::Caption,
                tokens.text_secondary,
                msg::codes_send_privately(),
            )
            .id("new-code-hint")
            .width(FILL)
            .min_height(48.0),
            48.0,
        )
        .gap(21.0)
        .push(
            code_box(tokens, "new-code-box", code_box_height)
                .align_items(Alignment::Center)
                .child(shown),
            code_box_height,
        )
        .gap(10.0)
        .push(
            filled(tokens)
                .id("new-code-copy")
                .width(FILL)
                .height(40.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .rounded(RADIUS_CONTROL)
                .on_click(model.admin(AdminCommand::CopyNewJoinCode))
                .child(icon(Icon::Copy, 14.0, tokens.on_accent))
                .child(text(
                    TextRole::LabelStrong,
                    tokens.on_accent,
                    msg::codes_copy(),
                )),
            40.0,
        )
        .gap(8.0)
        .push(
            // The QR code, where it was: the same code as a picture.
            Row::new()
                .width(FILL)
                .height(40.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .child(
                    paragraph(TextRole::Caption, tokens.text_muted, msg::codes_show_qr())
                        .id("new-code-qr-hint")
                        .flex(1.0),
                )
                .child(
                    surfaced!(
                        icon_button(
                            tokens,
                            Icon::Qr,
                            16.0,
                            tokens.text,
                            (40.0, 40.0),
                            RADIUS_CONTROL,
                            hover,
                        )
                        .id("new-code-qr")
                        .on_click(model.admin(AdminCommand::ShowJoinQr)),
                        tokens.control
                    )
                    .named(msg::prompt_qr_title()),
                ),
            40.0,
        )
        .gap(21.0)
        .push(Rect::new(FILL, 1.0).background(tokens.hairline), 1.0)
        .gap(19.0)
        .push(
            Row::new()
                .height(16.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Control,
                    tokens.text_muted,
                    msg::codes_settings_used(),
                )),
            16.0,
        )
        .gap(12.0)
        .push(labels, 16.0)
        .gap(9.0)
        .push(fields, FIELD)
        .gap(12.0)
        .push(field_label(tokens, msg::codes_note()), 16.0)
        .gap(9.0)
        // The note it was made with: a code cannot be changed.
        .push(
            note_box.child(if created.note.is_empty() {
                text(TextRole::Body, tokens.text_muted, msg::codes_no_note())
            } else {
                text(TextRole::Body, tokens.text, &created.note)
            }),
            FIELD,
        )
        .gap(20.0)
        .push(
            Row::new()
                .width(FILL)
                .min_height(16.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .child(icon(Icon::Clock, 13.0, tokens.text_muted))
                .child(
                    paragraph(TextRole::Caption, tokens.text_muted, &created.validity)
                        .id("new-code-validity")
                        .flex(1.0),
                ),
            16.0,
        );

    panel(tokens, content)
}

/// The glass of the panel of a new code around `content`.
fn panel(tokens: &Tokens, content: Tall) -> Stack {
    let (column, _) = content.finish();
    glass(
        &tokens.panel_reading,
        column.padding_custom(
            Padding::new()
                .top(PADDING)
                .right(PADDING)
                .bottom(PADDING - 1.0)
                .left(PADDING),
        ),
    )
    .id("new-code")
    .width(PANEL_WIDTH)
}
